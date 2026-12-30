use omni_core::{Anomaly, Disconnect, End, Input, Output, PlaybackId};
use serde_json::{Value, json};
use tokio::time::Instant;

/// Records when things happened, but never what was said.
///
/// Everything in it is a number or a fixed name. Server IDs are replaced by
/// `r1`, `r2` and so on. Addresses, keys and the server's messages stay out.
pub struct Trace {
    started: Instant,
    replies: Vec<String>,
    events: Vec<Value>,
    /// The queue that is audible now, as far as the player has reported.
    heard: Option<PlaybackId>,
    /// A queue that was told to stop and has not reported back yet.
    stopping: Option<(PlaybackId, Instant)>,
}

impl Default for Trace {
    fn default() -> Self {
        Self::new()
    }
}

impl Trace {
    pub fn new() -> Self {
        Self {
            started: Instant::now(),
            replies: Vec::new(),
            events: Vec::new(),
            heard: None,
            stopping: None,
        }
    }

    /// `fields` must be an object. Pass numbers and fixed names only.
    pub fn record(&mut self, event: &str, mut fields: Value) {
        fields["at_ms"] = json!(self.started.elapsed().as_millis() as u64);
        fields["event"] = json!(event);
        self.events.push(fields);
    }

    pub fn record_reply(&mut self, event: &str, response_id: &str, mut fields: Value) {
        fields["reply"] = json!(self.alias(response_id));
        self.record(event, fields);
    }

    pub fn record_anomaly(&mut self, anomaly: &Anomaly) {
        let kind = match anomaly {
            Anomaly::UnidentifiedAudio { .. } => "unidentified_audio",
            Anomaly::AudioAfterEnd { .. } => "audio_after_end",
            Anomaly::UndecodableAudio { .. } => "undecodable_audio",
            Anomaly::CaptureRateMismatch { .. } => "capture_rate_mismatch",
        };
        self.record("anomaly", json!({"kind": kind}));
    }

    pub fn alias(&mut self, response_id: &str) -> String {
        let known = self.replies.iter().position(|id| id == response_id);
        let index = known.unwrap_or_else(|| {
            self.replies.push(response_id.to_owned());
            self.replies.len() - 1
        });
        format!("r{}", index + 1)
    }

    pub fn events(&self) -> &[Value] {
        &self.events
    }

    pub fn into_events(self) -> Vec<Value> {
        self.events
    }

    /// Records what the host reports or the user does, as the session gets it.
    pub(crate) fn input(&mut self, input: &Input) {
        match input {
            Input::Connected => self.record("connected", json!({})),
            Input::Close => self.record("hang_up", json!({})),
            Input::SetMuted(true) => self.record("muted", json!({})),
            Input::SetMuted(false) => self.record("unmuted", json!({})),
            Input::Text { reply, .. } => self.record("text_sent", json!({"wants_answer": reply})),
            Input::Interrupt => self.record("stop_pressed", json!({})),
            Input::PlaybackProgress { id, rendered } => {
                if rendered.frames > 0 && self.heard.as_ref() != Some(id) {
                    self.heard = Some(id.clone());
                    self.record_reply("playback_started", &id.response_id, json!({}));
                }
            }
            Input::PlaybackEnded { id, rendered } => {
                let mut fields = json!({"heard_ms": rendered.as_millis()});
                // Until the player had dropped its queue. The device still plays
                // what it was given before that.
                if let Some((_, since)) = self.stopping.take_if(|(stopping, _)| stopping == id) {
                    let took = since.elapsed().as_micros() as f64 / 1000.0;
                    fields["queue_clear_ms"] = json!(took);
                }
                self.record_reply("playback_ended", &id.response_id, fields);
            }
            // Captured audio arrives 50 times a second and says nothing here.
            // The effects of the others are recorded as outputs.
            Input::Captured(_)
            | Input::Decoded { .. }
            | Input::Heartbeat
            | Input::ServerEvent(_)
            | Input::Disconnected(_) => {}
        }
    }

    /// Records what the session decided, at the moment it did.
    pub(crate) fn output(&mut self, output: &Output) {
        match output {
            Output::Ready { .. } => self.record("ready", json!({})),
            Output::Ended(end) => self.record("ended", json!({"cause": cause(end)})),
            Output::ServerError(error) => {
                let code = code(error.code.as_deref());
                self.record("server_error", json!({"code": code}));
            }
            Output::Play { id, pcm } => {
                let fields = json!({"frames": pcm.samples.len(), "sample_rate": pcm.sample_rate});
                self.record_reply("audio", &id.response_id, fields);
            }
            Output::Finish { id } => {
                self.record_reply("audio_complete", &id.response_id, json!({}));
            }
            Output::Stop { id } => {
                self.stopping = Some((id.clone(), Instant::now()));
                self.record_reply("stopped", &id.response_id, json!({}));
            }
            Output::ReplyCompleted { response_id } => {
                self.record_reply("reply_completed", response_id, json!({}));
            }
            Output::ReplyInterrupted { response_id } => {
                self.record_reply("reply_interrupted", response_id, json!({}));
            }
            Output::TextAccepted => self.record("text_accepted", json!({})),
            Output::TextRejected(_) => self.record("text_rejected", json!({})),
            Output::Anomaly(anomaly) => self.record_anomaly(anomaly),
            Output::Decode { id, .. } => {
                self.record_reply("encoded_audio", &id.playback.response_id, json!({}));
            }
            Output::Send(_) | Output::ReplyText { .. } => {}
        }
    }
}

fn cause(end: &End) -> String {
    match end {
        End::ClosedByUser => "closed_by_user".into(),
        End::ClosedByServer { .. } => "closed_by_server".into(),
        End::Failed(error) => format!("server_error {}", code(error.code.as_deref())),
        End::Disconnected(cause) => match cause {
            Disconnect::Unreachable { .. } => "unreachable",
            Disconnect::HandshakeTimedOut => "handshake_timed_out",
            Disconnect::Lost { .. } => "connection_lost",
            Disconnect::Backlogged => "backlogged",
            Disconnect::InvalidEvent => "invalid_event",
        }
        .into(),
    }
}

/// A server chooses its own codes. Lets through what looks like one, so that a
/// sentence put in its place cannot end up in a trace.
fn code(code: Option<&str>) -> &str {
    let is_name = |code: &&str| {
        code.len() <= 64
            && code
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    };
    match code {
        None | Some("") => "unknown",
        Some(code) => Some(code).filter(is_name).unwrap_or("unrecognized"),
    }
}
