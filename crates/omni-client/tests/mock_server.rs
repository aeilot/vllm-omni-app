//! Runs conversations over real sockets against a scripted local server.

use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use futures_util::{SinkExt, StreamExt};
use omni_client::{Timing, Trace, run};
use omni_core::profile::{FishRealtime, MiniCpmNative, Profile, Qwen3Vad};
use omni_core::{Disconnect, End, Endpoint, Input, Output, Pcm, Rendered};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
use tokio_tungstenite::{WebSocketStream, accept_hdr_async};

/// Long enough that only a hang reaches it.
const PATIENCE: Duration = Duration::from_secs(10);
const SHORT: Duration = Duration::from_millis(150);

fn patient() -> Timing {
    Timing {
        handshake: PATIENCE,
        heartbeat: PATIENCE,
        close: PATIENCE,
    }
}

/// The app's side of a running conversation.
struct App {
    inputs: mpsc::UnboundedSender<Input>,
    outputs: mpsc::UnboundedReceiver<Output>,
    trace: Arc<Mutex<Trace>>,
}

impl App {
    fn start(scheme: &str, port: u16, profile: impl Profile + Send + 'static, t: Timing) -> Self {
        let endpoint = Endpoint::parse(&format!("{scheme}://localhost:{port}")).unwrap();
        let (inputs, input_queue) = mpsc::unbounded_channel();
        let (output_queue, outputs) = mpsc::unbounded_channel();
        let trace = Arc::new(Mutex::new(Trace::new()));
        let recorder = trace.clone();
        tokio::spawn(async move {
            let trace = Some(&*recorder);
            run(
                &endpoint,
                None,
                profile,
                t,
                input_queue,
                output_queue,
                trace,
            )
            .await
        });
        Self {
            inputs,
            outputs,
            trace,
        }
    }

    fn send(&self, input: Input) {
        self.inputs.send(input).unwrap();
    }

    async fn next(&mut self) -> Output {
        let output = timeout(PATIENCE, self.outputs.recv()).await;
        output.expect("the client hung").expect("no more outputs")
    }

    /// Skips to the end and checks that nothing follows it.
    async fn end(mut self) -> End {
        loop {
            if let Output::Ended(end) = self.next().await {
                let after = timeout(PATIENCE, self.outputs.recv()).await;
                assert_eq!(after.expect("the client kept running"), None);
                return end;
            }
        }
    }
}

struct Server {
    socket: WebSocketStream<TcpStream>,
    path: String,
}

impl Server {
    async fn accept(listener: &TcpListener) -> Self {
        let (tcp, _) = listener.accept().await.unwrap();
        let path = Arc::new(Mutex::new(String::new()));
        let seen = path.clone();
        #[allow(clippy::result_large_err)] // The callback's signature is fixed.
        let record = move |request: &Request, response: Response| {
            *seen.lock().unwrap() = request.uri().to_string();
            Ok(response)
        };
        let socket = accept_hdr_async(tcp, record).await.unwrap();
        let path = path.lock().unwrap().clone();
        Self { socket, path }
    }

    async fn send(&mut self, event: Value) {
        let message = Message::text(event.to_string());
        self.socket.send(message).await.unwrap();
    }

    /// The next event, or `None` once the connection is gone.
    async fn receive(&mut self) -> Option<Value> {
        loop {
            let message = timeout(PATIENCE, self.socket.next()).await;
            match message.expect("the client sent nothing") {
                Some(Ok(Message::Text(text))) => return Some(serde_json::from_str(&text).unwrap()),
                Some(Ok(Message::Close(_)) | Err(_)) | None => return None,
                Some(Ok(_)) => {}
            }
        }
    }

    async fn open_session(&mut self) -> Value {
        let opening = self.receive().await.unwrap();
        self.send(json!({"type": "session.created", "session": {}}))
            .await;
        self.send(json!({"type": "session.updated", "session": {
            "capabilities": {"input_modes": ["append_audio_chunk", "append_text", "a secret mode"]},
        }}))
        .await;
        opening
    }
}

async fn listen() -> (TcpListener, u16) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    (listener, port)
}

async fn connected(profile: impl Profile + Send + 'static, timing: Timing) -> (App, Server) {
    let (listener, port) = listen().await;
    let mut app = App::start("ws", port, profile, timing);
    let mut server = Server::accept(&listener).await;
    server.open_session().await;
    assert!(matches!(app.next().await, Output::Ready { .. }));
    (app, server)
}

fn audio(response_id: &str) -> Value {
    json!({"type": "response.output_audio.delta", "response_id": response_id,
        "delta": BASE64.encode([1, 0, 2, 0]), "format": "pcm16", "sample_rate_hz": 24000})
}

#[tokio::test]
async fn exchanges_a_session_and_audio() {
    let (listener, port) = listen().await;
    let mut app = App::start("ws", port, Qwen3Vad::default(), patient());
    let mut server = Server::accept(&listener).await;
    assert_eq!(
        server.path,
        "/v1/realtime?duplex=1&model=Qwen%2FQwen3-Omni-30B-A3B-Instruct&autostart=0"
    );
    assert_eq!(server.open_session().await["type"], "session.update");
    assert!(matches!(app.next().await, Output::Ready { .. }));

    app.send(Input::Captured(Pcm {
        samples: vec![3, 4],
        sample_rate: 24_000,
    }));
    assert_eq!(
        server.receive().await.unwrap(),
        json!({"type": "input_audio_buffer.append", "audio": BASE64.encode([3, 0, 4, 0])})
    );

    server.send(audio("r1")).await;
    let Output::Play { id, pcm } = app.next().await else {
        panic!("expected audio");
    };
    assert_eq!(id.response_id, "r1");
    assert_eq!(pcm.samples, [1, 2]);
}

#[tokio::test]
async fn carries_an_interruption_to_the_player_and_back() {
    let (mut app, mut server) = connected(Qwen3Vad::default(), patient()).await;
    server.send(audio("old")).await;
    let Output::Play { id, .. } = app.next().await else {
        panic!("expected audio");
    };
    server
        .send(json!({"type": "input_audio_buffer.speech_started"}))
        .await;
    assert_eq!(app.next().await, Output::Stop { id: id.clone() });
    let rendered = Rendered {
        frames: 128,
        sample_rate: 24_000,
    };
    app.send(Input::PlaybackEnded { id, rendered });
    let ack = server.receive().await.unwrap();
    assert_eq!(ack["type"], "playback.ack");
    assert_eq!(
        (&ack["response_id"], &ack["played_ms"]),
        (&json!("old"), &json!(5))
    );
}

/// Everything the server or the user puts in contains "secret".
#[tokio::test]
async fn a_trace_has_the_timing_and_nothing_else() {
    let (mut app, mut server) = connected(MiniCpmNative::default(), patient()).await;
    server.send(audio("secret-id")).await;
    server
        .send(json!({"type": "response.output_audio_transcript.delta",
            "response_id": "secret-id", "delta": "secret words"}))
        .await;
    let Output::Play { id, .. } = app.next().await else {
        panic!("expected audio");
    };
    let rendered = |frames| Rendered {
        frames,
        sample_rate: 24_000,
    };
    for frames in [0, 480, 960] {
        app.send(Input::PlaybackProgress {
            id: id.clone(),
            rendered: rendered(frames),
        });
    }
    app.send(Input::Text {
        text: "secret question".into(),
        reply: true,
    });
    while app.next().await != (Output::Stop { id: id.clone() }) {}
    tokio::time::sleep(Duration::from_millis(30)).await;
    app.send(Input::PlaybackEnded {
        id,
        rendered: rendered(1200),
    });
    server
        .send(json!({"type": "error", "error": {
            "code": "a secret sentence", "message": "secret message"}}))
        .await;
    while !matches!(app.next().await, Output::ServerError(_)) {}
    server
        .send(json!({"type": "session.closed", "reason": "secret reason"}))
        .await;
    let trace = app.trace.clone();
    app.end().await;

    let trace = trace.lock().unwrap();
    let text = serde_json::to_string(trace.events()).unwrap();
    assert!(!text.contains("secret"), "{text}");
    assert!(!text.contains("localhost"), "{text}");
    let names: Vec<_> = trace.events().iter().map(|e| &e["event"]).collect();
    assert_eq!(
        names,
        [
            "connected",
            "ready",
            "audio",
            "playback_started",
            "text_sent",
            "stopped",
            "reply_interrupted",
            "playback_ended",
            "playback_ack",
            "server_error",
            "ended",
        ]
    );
    let ready = &trace.events()[1];
    assert_eq!(ready["text_input"], "available");
    assert_eq!(
        ready["input_modes"],
        json!(["append_audio_chunk", "append_text", "unrecognized"])
    );
    let ended = &trace.events()[7];
    assert_eq!(
        (&ended["reply"], &ended["heard_ms"]),
        (&json!("r1"), &json!(50))
    );
    let took = ended["queue_clear_ms"].as_f64().unwrap();
    assert!((30.0..5000.0).contains(&took), "{took}");
    let ack = &trace.events()[8];
    assert_eq!(
        (&ack["reply"], &ack["played_ms"]),
        (&json!("r1"), &json!(50))
    );
    assert_eq!(trace.events()[9]["code"], "unrecognized");
    assert_eq!(trace.events()[10]["cause"], "closed_by_server");
}

#[tokio::test]
async fn closing_waits_for_the_server_then_closes_the_socket() {
    let (app, mut server) = connected(MiniCpmNative::default(), patient()).await;
    app.send(Input::Close);
    let request = server.receive().await.unwrap();
    assert_eq!(request["type"], "session.close");
    server.send(json!({"type": "session.closed"})).await;
    let goodbye = timeout(PATIENCE, server.socket.next()).await.unwrap();
    assert!(
        matches!(goodbye, Some(Ok(Message::Close(_)))),
        "{goodbye:?}"
    );
    assert_eq!(app.end().await, End::ClosedByUser);
}

/// A hosted session is billed until its socket closes.
#[tokio::test]
async fn a_backend_without_a_close_event_is_hung_up_on_at_once() {
    let (app, mut server) = connected(FishRealtime::default(), patient()).await;
    let started = Instant::now();
    app.send(Input::Close);
    let goodbye = timeout(PATIENCE, server.socket.next()).await.unwrap();
    assert!(
        matches!(goodbye, Some(Ok(Message::Close(_)))),
        "{goodbye:?}"
    );
    assert_eq!(app.end().await, End::ClosedByUser);
    assert!(started.elapsed() < PATIENCE / 2);
}

#[tokio::test]
async fn closing_does_not_wait_forever() {
    let timing = Timing {
        close: SHORT,
        ..patient()
    };
    let (app, _server) = connected(Qwen3Vad::default(), timing).await;
    let started = Instant::now();
    app.send(Input::Close);
    assert_eq!(app.end().await, End::ClosedByUser);
    assert!(started.elapsed() < PATIENCE / 2);
}

#[tokio::test]
async fn dropping_the_input_sender_closes_the_session() {
    let (mut app, mut server) = connected(Qwen3Vad::default(), patient()).await;
    app.inputs = mpsc::unbounded_channel().0;
    assert_eq!(server.receive().await.unwrap()["type"], "session.close");
    server.send(json!({"type": "session.closed"})).await;
    assert_eq!(app.end().await, End::ClosedByUser);
}

#[tokio::test]
async fn losing_the_server_stops_playback_first() {
    let (mut app, mut server) = connected(Qwen3Vad::default(), patient()).await;
    server.send(audio("r1")).await;
    let Output::Play { id, .. } = app.next().await else {
        panic!("expected audio");
    };
    drop(server);
    assert_eq!(app.next().await, Output::Stop { id });
    let end = app.end().await;
    assert!(
        matches!(end, End::Disconnected(Disconnect::Lost { .. })),
        "{end:?}"
    );
}

#[tokio::test]
async fn invalid_json_ends_the_session() {
    let (app, mut server) = connected(Qwen3Vad::default(), patient()).await;
    server.socket.send(Message::text("{broken")).await.unwrap();
    assert_eq!(app.end().await, End::Disconnected(Disconnect::InvalidEvent));
}

#[tokio::test]
async fn silence_during_the_handshake_times_out() {
    let timing = Timing {
        handshake: SHORT,
        ..patient()
    };
    let timed_out = End::Disconnected(Disconnect::HandshakeTimedOut);

    // The WebSocket opens, but the session never does.
    let (listener, port) = listen().await;
    let app = App::start("ws", port, Qwen3Vad::default(), timing);
    let _server = Server::accept(&listener).await;
    assert_eq!(app.end().await, timed_out);

    // Not even the WebSocket opens.
    let app = App::start("ws", port, Qwen3Vad::default(), timing);
    let _tcp = listener.accept().await.unwrap();
    assert_eq!(app.end().await, timed_out);
}

#[tokio::test]
async fn user_can_give_up_while_connecting() {
    let (listener, port) = listen().await;
    let app = App::start("ws", port, Qwen3Vad::default(), patient());
    let _tcp = listener.accept().await.unwrap();
    app.send(Input::Close);
    assert_eq!(app.end().await, End::ClosedByUser);
}

#[tokio::test]
async fn unreachable_servers_say_why() {
    let (listener, port) = listen().await;
    let app = App::start("ws", port, Qwen3Vad::default(), patient());
    let (mut tcp, _) = listener.accept().await.unwrap();
    let mut request = [0; 1024];
    let _ = tcp.read(&mut request).await.unwrap();
    tcp.write_all(b"HTTP/1.1 401 Unauthorized\r\ncontent-length: 0\r\n\r\n")
        .await
        .unwrap();
    let End::Disconnected(Disconnect::Unreachable { detail }) = app.end().await else {
        panic!("expected a refusal");
    };
    assert!(detail.contains("401"), "{detail}");

    drop((tcp, listener));
    let app = App::start("ws", port, Qwen3Vad::default(), patient());
    let end = app.end().await;
    assert!(
        matches!(end, End::Disconnected(Disconnect::Unreachable { .. })),
        "{end:?}"
    );
}

#[tokio::test]
async fn heartbeats_keep_a_quiet_session_alive() {
    let timing = Timing {
        heartbeat: SHORT,
        ..patient()
    };
    let (_app, mut server) = connected(MiniCpmNative::default(), timing).await;
    // Reading also answers the client's pings, so this outlives the point where
    // an unresponsive server would be given up.
    for _ in 0..5 {
        assert_eq!(server.receive().await.unwrap()["type"], "session.heartbeat");
    }
}

#[tokio::test]
async fn a_server_that_stops_responding_is_given_up() {
    let timing = Timing {
        heartbeat: SHORT,
        ..patient()
    };
    let (app, _server) = connected(MiniCpmNative::default(), timing).await;
    let end = app.end().await;
    assert!(
        matches!(end, End::Disconnected(Disconnect::Lost { .. })),
        "{end:?}"
    );
}

#[tokio::test]
async fn an_upload_that_cannot_keep_up_ends_the_session() {
    let (app, _server) = connected(Qwen3Vad::default(), patient()).await;
    // The server never reads, so its receive window and our queue both fill.
    for _ in 0..4000 {
        app.send(Input::Captured(Pcm {
            samples: vec![0; 24_000],
            sample_rate: 24_000,
        }));
    }
    assert_eq!(app.end().await, End::Disconnected(Disconnect::Backlogged));
}

#[tokio::test]
async fn untrusted_certificates_are_refused() {
    let key = rcgen::generate_simple_self_signed(["localhost".to_owned()]).unwrap();
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![key.cert.der().clone()],
            rustls::pki_types::PrivateKeyDer::try_from(key.signing_key.serialize_der()).unwrap(),
        )
        .unwrap();
    let (listener, port) = listen().await;
    let app = App::start("wss", port, Qwen3Vad::default(), patient());
    let (tcp, _) = listener.accept().await.unwrap();
    let accepted = tokio_rustls::TlsAcceptor::from(Arc::new(config))
        .accept(tcp)
        .await;
    assert!(accepted.is_err(), "the client accepted the certificate");
    let End::Disconnected(Disconnect::Unreachable { detail }) = app.end().await else {
        panic!("expected a refusal");
    };
    assert!(detail.contains("certificate"), "{detail}");
}
