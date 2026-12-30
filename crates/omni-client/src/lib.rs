//! Runs an [`omni_core::Session`] over a WebSocket.
//!
//! The session makes every decision. This crate only owns what a deterministic
//! replay cannot: the socket, TLS and time.

mod api_key;
mod socket;
mod trace;

pub use api_key::{ApiKey, InvalidApiKey};
pub use trace::Trace;

use futures_util::{FutureExt, SinkExt, StreamExt, future::FusedFuture};
use omni_core::profile::Profile;
use omni_core::{Disconnect, Endpoint, Input, Output, Phase, Session};
use std::pin::pin;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::{Instant, MissedTickBehavior, interval_at, sleep, timeout};
use tokio_tungstenite::tungstenite::{Bytes, Error, Message};

/// Events that may wait for the network. At 20 ms of audio each this is about
/// 20 seconds, by which point the conversation is no longer live.
const SEND_QUEUE: usize = 1024;

#[derive(Debug, Clone, Copy)]
pub struct Timing {
    /// How long connecting and opening the session may take together.
    pub handshake: Duration,
    /// How often to keep the session alive and check that the server is there.
    /// A server that sends nothing for two intervals counts as lost.
    pub heartbeat: Duration,
    /// How long to wait for the server to confirm a close.
    pub close: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            handshake: Duration::from_secs(15),
            heartbeat: Duration::from_secs(30),
            close: Duration::from_secs(1),
        }
    }
}

/// Runs one conversation until it ends.
///
/// The host sends captured audio, player reports and user actions through
/// `inputs`, and carries out `outputs` in order. The last one is always
/// [`Output::Ended`]. [`Output::Send`] is handled here and never reaches the
/// host. Dropping the `inputs` sender closes the session.
///
/// An `api_key` is sent to `endpoint` and nowhere else, and only if the
/// connection is encrypted.
///
/// `trace` gets the timing of the conversation, if there is one.
pub async fn run(
    endpoint: &Endpoint,
    api_key: Option<ApiKey>,
    profile: impl Profile + Send + 'static,
    timing: Timing,
    mut inputs: mpsc::UnboundedReceiver<Input>,
    outputs: mpsc::UnboundedSender<Output>,
    trace: Option<&Mutex<Trace>>,
) {
    let session = Session::new(profile);
    let url = session.url(endpoint);
    let (send_queue, queued) = mpsc::channel(SEND_QUEUE);
    let mut driver = Driver {
        session,
        outputs,
        send_queue,
        trace,
    };
    let mut deadline = pin!(sleep(timing.handshake));

    let mut connecting = pin!(socket::connect(&url, api_key.as_ref()));
    let socket = loop {
        let input = tokio::select! {
            result = &mut connecting => match result {
                Ok(socket) => break socket,
                Err(detail) => Input::Disconnected(Disconnect::Unreachable { detail }),
            },
            () = &mut deadline => Input::Disconnected(Disconnect::HandshakeTimedOut),
            input = inputs.recv() => input.unwrap_or(Input::Close),
        };
        driver.feed(input);
        if driver.phase() == Phase::Ended {
            return;
        }
    };

    let (sink, mut incoming) = socket.split();
    // Writing runs beside reading, so a slow upload cannot delay the event that
    // stops playback.
    let mut writer = pin!(write(sink, queued).fuse());
    let mut heartbeat = interval_at(Instant::now() + timing.heartbeat, timing.heartbeat);
    heartbeat.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut unanswered = 0;
    let mut host_present = true;
    driver.feed(Input::Connected);

    while driver.phase() != Phase::Ended {
        let before = driver.phase();
        let input = tokio::select! {
            input = inputs.recv(), if host_present => input.unwrap_or_else(|| {
                host_present = false;
                Input::Close
            }),
            message = incoming.next() => {
                unanswered = 0;
                match read(message) {
                    Some(input) => input,
                    None => continue,
                }
            }
            result = &mut writer => Input::Disconnected(lost(result.err())),
            () = &mut deadline, if before != Phase::Ready => {
                Input::Disconnected(Disconnect::HandshakeTimedOut)
            }
            _ = heartbeat.tick(), if before == Phase::Ready => {
                if unanswered == 2 {
                    Input::Disconnected(Disconnect::Lost {
                        detail: "the server stopped responding".into(),
                    })
                } else {
                    unanswered += 1;
                    driver.send(Message::Ping(Bytes::new()));
                    Input::Heartbeat
                }
            }
        };
        driver.feed(input);
        if before != Phase::Closing && driver.phase() == Phase::Closing {
            deadline.as_mut().reset(Instant::now() + timing.close);
        }
    }

    // Flush what is queued and say goodbye, unless the socket already failed.
    drop(driver);
    if !writer.is_terminated() {
        let _ = timeout(timing.close, writer).await;
    }
}

struct Driver<'a> {
    session: Session,
    outputs: mpsc::UnboundedSender<Output>,
    send_queue: mpsc::Sender<Message>,
    trace: Option<&'a Mutex<Trace>>,
}

impl Driver<'_> {
    fn phase(&self) -> Phase {
        self.session.phase()
    }

    fn feed(&mut self, input: Input) {
        let mut accepted = true;
        self.record(|trace| trace.input(&input));
        for output in self.session.handle(input) {
            self.record(|trace| trace.output(&output));
            match output {
                Output::Send(event) => accepted &= self.send(Message::text(event.to_string())),
                // A host that stopped listening also drops its input sender.
                output => drop(self.outputs.send(output)),
            }
        }
        if !accepted {
            self.feed(Input::Disconnected(Disconnect::Backlogged));
        }
    }

    fn record(&self, event: impl FnOnce(&mut Trace)) {
        if let Some(trace) = self.trace {
            event(&mut trace.lock().unwrap_or_else(PoisonError::into_inner));
        }
    }

    /// Returns whether the message fit. A closed queue means the writer failed,
    /// which the main loop reports with its cause.
    fn send(&self, message: Message) -> bool {
        !matches!(
            self.send_queue.try_send(message),
            Err(mpsc::error::TrySendError::Full(_))
        )
    }
}

async fn write(
    mut sink: impl futures_util::Sink<Message, Error = Error> + Unpin,
    mut queued: mpsc::Receiver<Message>,
) -> Result<(), Error> {
    while let Some(message) = queued.recv().await {
        sink.send(message).await?;
    }
    sink.close().await
}

/// Returns `None` for frames that carry no event.
fn read(message: Option<Result<Message, Error>>) -> Option<Input> {
    Some(match message {
        Some(Ok(Message::Text(text))) => match serde_json::from_str(&text) {
            Ok(event) => Input::ServerEvent(event),
            Err(_) => Input::Disconnected(Disconnect::InvalidEvent),
        },
        Some(Ok(Message::Close(frame))) => Input::Disconnected(Disconnect::Lost {
            detail: match frame {
                Some(frame) => format!("closed by the server with code {}", frame.code),
                None => "closed by the server".into(),
            },
        }),
        Some(Ok(_)) => return None,
        Some(Err(error)) => Input::Disconnected(lost(Some(error))),
        None => Input::Disconnected(lost(None)),
    })
}

fn lost(error: Option<Error>) -> Disconnect {
    Disconnect::Lost {
        detail: error.map_or_else(|| "connection closed".into(), |error| error.to_string()),
    }
}
