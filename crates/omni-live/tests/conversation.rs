//! Runs the whole conversation in simulated time against a scripted model that
//! speaks Fish Audio's protocol. The session in between is the real one.

use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use omni_core::profile::FishRealtime;
use omni_core::{Input, Output, Pcm, Session};
use omni_live::{Report, Speech, Verdict, converse};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::{Instant, interval};

const RATE: u32 = 24_000;
const STORY: i16 = 1000;
const STOP: i16 = 2000;
const QUESTION: i16 = 3000;

/// The model recognizes a recording by its level.
fn recording(level: i16, seconds: usize) -> Pcm {
    Pcm {
        samples: vec![level; seconds * RATE as usize],
        sample_rate: RATE,
    }
}

/// How the scripted model behaves. The default does everything right.
#[derive(Clone)]
struct Model {
    hears_interruptions: bool,
    resumes_the_story: bool,
    confirms_text: bool,
    remembers_the_train: bool,
    answers_typed_questions: bool,
    /// The question is asked twice, the second time just before muting.
    questions_answered: usize,
    fails_after: Option<Duration>,
}

const GOOD: Model = Model {
    hears_interruptions: true,
    resumes_the_story: false,
    confirms_text: true,
    remembers_the_train: true,
    answers_typed_questions: true,
    questions_answered: 2,
    fails_after: None,
};

struct Server {
    model: Model,
    started: Instant,
    events: VecDeque<Value>,
    replies: usize,
    /// The reply being spoken and how many 320 ms pieces are left.
    speaking: Option<(String, usize)>,
    next_piece: Instant,
    heard: Option<i16>,
    silent_chunks: usize,
    questions: usize,
}

impl Server {
    fn new(model: Model) -> Self {
        let now = Instant::now();
        Self {
            model,
            started: now,
            events: VecDeque::from([json!({"type": "session.created", "session": {}})]),
            replies: 0,
            speaking: None,
            next_piece: now,
            heard: None,
            silent_chunks: 0,
            questions: 0,
        }
    }

    fn reply(&mut self, text: &str, pieces: usize) {
        self.cancel();
        self.replies += 1;
        let id = format!("resp_secret_{}", self.replies);
        self.events
            .push_back(json!({"type": "response.created", "response": {"id": id}}));
        self.events
            .push_back(json!({"type": "response.output_audio_transcript.delta",
                "response_id": id, "delta": text}));
        self.speaking = Some((id, pieces));
        self.next_piece = Instant::now();
    }

    fn cancel(&mut self) {
        if let Some((id, _)) = self.speaking.take() {
            self.events.push_back(json!({"type": "response.done",
                "response": {"id": id, "status": "cancelled"}}));
        }
    }

    fn receive(&mut self, event: &Value) {
        match event["type"].as_str().unwrap() {
            "session.update" => self
                .events
                .push_back(json!({"type": "session.updated", "session": {}})),
            "input_audio_buffer.append" => self.listen(event["audio"].as_str().unwrap()),
            "conversation.item.create" => {
                let mut item = event["item"].clone();
                if !self.model.confirms_text {
                    item["content"] = json!([]);
                }
                self.events
                    .push_back(json!({"type": "conversation.item.added", "item": item}));
            }
            "response.create" if self.model.answers_typed_questions => self.reply("Osaka.", 3),
            "response.create" => {}
            "response.cancel" => self.cancel(),
            other => panic!("Fish has no {other} event"),
        }
    }

    fn listen(&mut self, audio: &str) {
        let bytes = BASE64.decode(audio).unwrap();
        let level = i16::from_le_bytes([bytes[0], bytes[1]]);
        if level == 0 {
            self.silent_chunks += 1;
            return;
        }
        self.silent_chunks = 0;
        if self.heard.replace(level).is_none() && self.model.hears_interruptions {
            self.cancel();
            self.events
                .push_back(json!({"type": "input_audio_buffer.speech_started"}));
        }
    }

    fn tick(&mut self) {
        if self
            .model
            .fails_after
            .is_some_and(|time| self.started.elapsed() >= time)
        {
            self.events.push_back(json!({"type": "error",
                "error": {"code": "engine_failed", "message": "Kyoto broke it"}}));
        }
        // Fish takes a pause from the audio itself, so sending nothing is not one.
        if self.silent_chunks >= 25 {
            let heard = self.heard.take();
            if heard == Some(QUESTION) {
                self.questions += 1;
                if self.questions > self.model.questions_answered {
                    return;
                }
            }
            match heard {
                Some(STORY) => self.reply("Kyoto was founded in 794.", 200),
                Some(STOP) if self.model.resumes_the_story => self.reply("As I was saying,", 30),
                Some(STOP) if self.model.hears_interruptions => self.reply("Okay.", 2),
                Some(QUESTION) if self.model.remembers_the_train => {
                    self.reply("You're going to Osaka by train.", 6);
                }
                Some(QUESTION) => self.reply("You're going to Osaka.", 6),
                _ => {}
            }
        }
        if let Some((id, pieces)) = &mut self.speaking
            && Instant::now() >= self.next_piece
        {
            self.next_piece += Duration::from_millis(320);
            if *pieces > 0 {
                *pieces -= 1;
                let audio = BASE64.encode(vec![1; RATE as usize * 2 * 320 / 1000]);
                self.events
                    .push_back(json!({"type": "response.output_audio.delta",
                        "response_id": id, "delta": audio}));
            } else {
                self.events.push_back(json!({"type": "response.done",
                    "response": {"id": id, "status": "completed"}}));
                self.speaking = None;
            }
        }
    }
}

/// Stands in for `omni_client::run`, without a socket.
async fn serve(
    model: Model,
    mut inputs: mpsc::UnboundedReceiver<Input>,
    outputs: mpsc::UnboundedSender<Output>,
) {
    let mut session = Session::new(FishRealtime::default());
    let mut server = Server::new(model);
    let mut ticker = interval(Duration::from_millis(20));
    let mut pending = VecDeque::from([Input::Connected]);
    loop {
        while let Some(input) = pending.pop_front() {
            for output in session.handle(input) {
                match output {
                    Output::Send(event) => server.receive(&event),
                    Output::Ended(end) => {
                        let _ = outputs.send(Output::Ended(end));
                        return;
                    }
                    output => drop(outputs.send(output)),
                }
            }
            pending.extend(server.events.drain(..).map(Input::ServerEvent));
        }
        tokio::select! {
            input = inputs.recv() => pending.push_back(input.unwrap_or(Input::Close)),
            _ = ticker.tick() => {
                server.tick();
                pending.extend(server.events.drain(..).map(Input::ServerEvent));
            }
        }
    }
}

async fn call(model: Model, limit: u64) -> Report {
    let speech = Speech {
        story: recording(STORY, 4),
        stop: recording(STOP, 1),
        question: recording(QUESTION, 3),
    };
    let (inputs, input_queue) = mpsc::unbounded_channel();
    let (output_queue, outputs) = mpsc::unbounded_channel();
    tokio::spawn(serve(model, input_queue, output_queue));
    converse(inputs, outputs, &speech, Duration::from_secs(limit)).await
}

fn verdicts(report: &Report) -> [&'static str; 5] {
    report.checks().map(|(_, verdict)| verdict.name())
}

#[tokio::test(start_paused = true)]
async fn a_good_model_passes_every_check() {
    let report = call(GOOD, 180).await;
    assert_eq!(verdicts(&report), ["passed"; 5], "{report:#?}");
    assert_eq!(report.stopped_by, Some("speech"));
    assert!(report.stop_signal.unwrap() < Duration::from_millis(100));
    assert_eq!(report.end, "closed by the client");
    assert!(report.connected > Duration::from_secs(20));
    assert!(report.connected < Duration::from_secs(90));
}

#[tokio::test(start_paused = true)]
async fn the_trace_contains_nothing_that_was_said() {
    let report = call(GOOD, 180).await;
    let events = Value::from(report.events).to_string().to_lowercase();
    for private in ["osaka", "kyoto", "train", "okay", "resp_secret"] {
        assert!(!events.contains(private), "the trace contains {private}");
    }
    for event in ["ready", "speech", "reply_interrupted", "text_accepted"] {
        assert!(events.contains(event), "the trace lacks {event}");
    }
}

#[tokio::test(start_paused = true)]
async fn the_button_stops_a_model_that_does_not_listen() {
    let model = Model {
        hears_interruptions: false,
        ..GOOD
    };
    let report = call(model, 180).await;
    assert_eq!(report.playback, Verdict::Passed);
    assert_eq!(report.stopped_by, Some("button"));
    assert_eq!(report.stop_signal, None);
}

#[tokio::test(start_paused = true)]
async fn a_long_answer_to_stop_needs_a_human() {
    let model = Model {
        resumes_the_story: true,
        ..GOOD
    };
    let report = call(model, 180).await;
    assert!(matches!(report.playback, Verdict::Unverified(_)));
}

#[tokio::test(start_paused = true)]
async fn each_shortcoming_shows_up_in_its_own_check() {
    for (model, expected) in [
        (
            Model {
                confirms_text: false,
                ..GOOD
            },
            ["passed", "unverified", "passed", "passed", "passed"],
        ),
        (
            Model {
                remembers_the_train: false,
                ..GOOD
            },
            ["passed", "passed", "failed", "passed", "passed"],
        ),
        (
            Model {
                answers_typed_questions: false,
                ..GOOD
            },
            ["passed", "passed", "passed", "failed", "passed"],
        ),
        (
            Model {
                questions_answered: 1,
                ..GOOD
            },
            ["passed", "passed", "passed", "passed", "failed"],
        ),
    ] {
        let report = call(model, 180).await;
        assert_eq!(verdicts(&report), expected, "{report:#?}");
    }
}

#[tokio::test(start_paused = true)]
async fn the_time_limit_hangs_up() {
    let report = call(GOOD, 6).await;
    assert_eq!(verdicts(&report), ["not run"; 5]);
    assert_eq!(report.end, "time limit");
    assert!(report.connected <= Duration::from_secs(7));
}

#[tokio::test(start_paused = true)]
async fn a_failing_server_ends_the_run_without_leaking_its_message() {
    let model = Model {
        fails_after: Some(Duration::from_secs(12)),
        ..GOOD
    };
    let report = call(model, 180).await;
    assert_eq!(report.end, "server error engine_failed");
    assert_eq!(report.recall, Verdict::NotRun);
    assert!(!Value::from(report.events).to_string().contains("Kyoto"));
}
