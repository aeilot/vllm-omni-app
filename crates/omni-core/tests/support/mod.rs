//! Drives a [`Session`] with synthetic server events and a simulated player.

#![allow(dead_code)] // Each test file uses a different part of this module.

use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use omni_core::profile::ServerError;
use omni_core::profile::{FishRealtime, MiniCpmNative, Profile, Qwen3Vad, TextUnavailable};
use omni_core::{Anomaly, ChunkId, End, Input, Output, Pcm, PlaybackId, Rendered, Session};
use serde_json::{Value, json};
use std::collections::VecDeque;

pub const RATE: u32 = 24_000;

/// One second of audio. `level` identifies whose samples reach the speaker.
pub fn pcm(level: i16) -> Pcm {
    Pcm {
        samples: vec![level; RATE as usize],
        sample_rate: RATE,
    }
}

pub fn audio(response_id: &str, level: i16) -> Value {
    audio_frames(response_id, level, RATE as usize)
}

pub fn audio_frames(response_id: &str, level: i16, frames: usize) -> Value {
    let bytes = level.to_le_bytes().repeat(frames);
    json!({
        "type": "response.output_audio.delta",
        "response_id": response_id,
        "delta": BASE64.encode(bytes),
        "format": "pcm16",
        "sample_rate_hz": RATE,
    })
}

/// A chunk the session cannot decode itself, so its decode can be held back.
pub fn wav(response_id: &str) -> Value {
    json!({
        "type": "response.output_audio.delta",
        "response_id": response_id,
        "delta": BASE64.encode("RIFF"),
        "format": "wav",
    })
}

pub fn created(id: &str) -> Value {
    json!({"type": "response.created", "response": {"id": id}})
}

pub fn audio_done(id: &str) -> Value {
    json!({"type": "response.output_audio.done", "response_id": id})
}

pub fn done(id: &str, status: &str) -> Value {
    json!({"type": "response.done", "response": {"id": id, "status": status}})
}

pub fn cleared(id: &str) -> Value {
    json!({"type": "output_audio_buffer.cleared", "response_id": id})
}

pub fn speech_started() -> Value {
    json!({"type": "input_audio_buffer.speech_started", "item_id": "next", "audio_start_ms": 1000})
}

/// Holds one queue at a time, as a native player would.
#[derive(Default)]
pub struct Player {
    active: Option<PlaybackId>,
    queue: VecDeque<i16>,
    rendered: u64,
    finishing: bool,
    reports: VecDeque<Input>,
}

impl Player {
    fn end(&mut self) {
        let id = self.active.take().expect("a queue is active");
        self.queue.clear();
        self.finishing = false;
        let rendered = Rendered {
            frames: std::mem::take(&mut self.rendered),
            sample_rate: RATE,
        };
        self.reports
            .push_back(Input::PlaybackEnded { id, rendered });
    }

    fn play(&mut self, id: PlaybackId, pcm: Pcm) {
        let active = self.active.get_or_insert_with(|| id.clone());
        assert_eq!(*active, id, "played over a live queue");
        assert!(!self.finishing, "played after Finish");
        self.queue.extend(pcm.samples);
    }

    fn finish(&mut self, id: PlaybackId) {
        assert_eq!(self.active, Some(id), "finished a queue that is not live");
        self.finishing = true;
        if self.queue.is_empty() {
            self.end();
        }
    }

    fn stop(&mut self, id: PlaybackId) {
        if self.active == Some(id) {
            self.end();
        }
    }

    fn render(&mut self, frames: usize) -> Vec<i16> {
        let count = frames.min(self.queue.len());
        let mut output: Vec<i16> = self.queue.drain(..count).collect();
        output.resize(frames, 0);
        if let Some(id) = self.active.clone() {
            self.rendered += count as u64;
            let rendered = Rendered {
                frames: self.rendered,
                sample_rate: RATE,
            };
            self.reports
                .push_back(Input::PlaybackProgress { id, rendered });
            if self.finishing && self.queue.is_empty() {
                self.end();
            }
        }
        output
    }
}

pub struct Replay {
    pub session: Session,
    pub sent: Vec<Value>,
    pub decodes: Vec<ChunkId>,
    pub completed: Vec<String>,
    pub interrupted: Vec<String>,
    pub text: Vec<(String, String)>,
    pub accepted: usize,
    pub anomalies: Vec<Anomaly>,
    pub rejected: Vec<TextUnavailable>,
    pub ready: Vec<Result<(), TextUnavailable>>,
    pub errors: Vec<ServerError>,
    pub ended: Vec<End>,
    /// Keeps player reports from reaching the session until released.
    pub hold_reports: bool,
    player: Player,
}

impl Replay {
    /// A session that has not heard from the server yet.
    pub fn new(profile: impl Profile + Send + 'static) -> Self {
        Self {
            session: Session::new(profile),
            sent: Vec::new(),
            decodes: Vec::new(),
            completed: Vec::new(),
            interrupted: Vec::new(),
            text: Vec::new(),
            accepted: 0,
            anomalies: Vec::new(),
            rejected: Vec::new(),
            ready: Vec::new(),
            errors: Vec::new(),
            ended: Vec::new(),
            hold_reports: false,
            player: Player::default(),
        }
    }

    pub fn fish() -> Self {
        let mut replay = Self::new(FishRealtime::default());
        replay.server(json!({"type": "session.created", "session": {}}));
        replay.server(json!({"type": "session.updated", "session": {}}));
        replay
    }

    pub fn minicpm() -> Self {
        let mut replay = Self::new(MiniCpmNative::default());
        replay.server(json!({"type": "session.updated", "session": {
            "capabilities": {"input_modes": ["append_audio_chunk", "append_text"]},
            "extra_body": {"auto_response": true},
        }}));
        replay
    }

    pub fn qwen() -> Self {
        let mut replay = Self::new(Qwen3Vad::default());
        replay.server(
            json!({"type": "session.updated", "session": {"audio": {"input": {
                "turn_detection": {"type": "server_vad", "interrupt_response": true},
            }}}}),
        );
        replay
    }

    /// Reply `old` with one second queued, of which 128 frames were heard.
    pub fn playing_old(self) -> Self {
        let mut replay = self;
        replay.server(created("old"));
        replay.server(audio("old", OLD));
        assert_eq!(replay.render(128), vec![OLD; 128]);
        replay
    }

    pub fn server(&mut self, event: Value) {
        self.input(Input::ServerEvent(event));
    }

    pub fn input(&mut self, input: Input) {
        let outputs = self.session.handle(input);
        for output in outputs {
            assert!(self.ended.is_empty(), "output after the session ended");
            match output {
                Output::Ready { text_input } => self.ready.push(text_input),
                Output::Ended(end) => self.ended.push(end),
                Output::ServerError(error) => self.errors.push(error),
                Output::Send(event) => self.sent.push(event),
                Output::Decode { id, .. } => self.decodes.push(id),
                Output::Play { id, pcm } => self.player.play(id, pcm),
                Output::Finish { id } => self.player.finish(id),
                Output::Stop { id } => self.player.stop(id),
                Output::ReplyText { response_id, text } => self.text.push((response_id, text)),
                Output::TextAccepted => self.accepted += 1,
                Output::ReplyCompleted { response_id } => self.completed.push(response_id),
                Output::ReplyInterrupted { response_id } => self.interrupted.push(response_id),
                Output::TextRejected(reason) => self.rejected.push(reason),
                Output::Anomaly(anomaly) => self.anomalies.push(anomaly),
            }
        }
        self.deliver_reports();
    }

    pub fn release_reports(&mut self) {
        self.hold_reports = false;
        self.deliver_reports();
    }

    fn deliver_reports(&mut self) {
        while !self.hold_reports {
            let Some(report) = self.player.reports.pop_front() else {
                break;
            };
            self.input(report);
        }
    }

    pub fn finish_decode(&mut self, level: i16) {
        let id = self.decodes.remove(0);
        self.input(Input::Decoded {
            id,
            pcm: Some(pcm(level)),
        });
    }

    pub fn render(&mut self, frames: usize) -> Vec<i16> {
        let output = self.player.render(frames);
        self.deliver_reports();
        output
    }

    pub fn active(&self) -> Option<&str> {
        self.player
            .active
            .as_ref()
            .map(|id| id.response_id.as_str())
    }

    pub fn buffered(&self) -> usize {
        self.player.queue.len()
    }

    pub fn sent_types(&self) -> Vec<&str> {
        self.sent
            .iter()
            .map(|event| event["type"].as_str().unwrap())
            .collect()
    }

    pub fn acks(&self) -> Vec<(&str, u64)> {
        self.sent
            .iter()
            .filter(|event| event["type"] == "playback.ack")
            .map(|event| {
                (
                    event["response_id"].as_str().unwrap(),
                    event["played_ms"].as_u64().unwrap(),
                )
            })
            .collect()
    }

    #[track_caller]
    pub fn assert_silent(&mut self) {
        assert_eq!(self.buffered(), 0, "interrupted audio is still queued");
        assert_eq!(self.render(128), vec![0; 128], "the speaker is not silent");
    }
}

pub const OLD: i16 = 100;
pub const NEW: i16 = 200;
pub const LATE: i16 = 300;
