use super::{Action, Profile, ServerError, SessionConfig, TextEncoder, TextUnavailable, wire};
use crate::Pcm;
use serde_json::{Value, json};

const RATE: u32 = 24_000;
/// How far ahead of playback the server sends audio, to ride out a slow network.
/// It allows up to 500 ms and defaults to 100. This does not delay a reply.
const AUDIO_LEAD_MS: u32 = 300;
const DEFAULT_MODEL: &str = "realtime-1-mini";

/// Errors after which the server closes the connection.
const FATAL_ERRORS: [&str; 7] = [
    "no_free_session",
    "atd_unavailable",
    "engine_failed",
    "closed",
    "ws_error",
    "gateway_error",
    "protocol_violation",
];

/// Fish Audio Realtime1-Mini on Fish Audio's hosted API.
///
/// A vLLM-Omni server running the same model speaks a different protocol.
///
/// The server paces audio in real time and tracks what the user heard, so it
/// takes no playback reports. A session lasts, and is billed, until its socket
/// closes.
#[derive(Default)]
pub struct FishRealtime {
    config: SessionConfig,
}

impl FishRealtime {
    pub const ADDRESS: &str = "wss://api.fish.audio/v1/realtime";

    pub fn new(config: SessionConfig) -> Self {
        Self { config }
    }
}

impl Profile for FishRealtime {
    fn query(&self) -> Vec<(&str, &str)> {
        let model = self.config.model.as_deref().unwrap_or(DEFAULT_MODEL);
        vec![("model", model)]
    }

    /// Leaves turn detection at its default, where speech interrupts a reply.
    fn open_session(&self) -> Value {
        let format = json!({"type": "audio/pcm", "rate": RATE});
        let session = json!({
            "type": "realtime",
            "audio": {"input": {"format": format}, "output": {"format": format}},
            "fish": {"audio_lead_ms": AUDIO_LEAD_MS},
        });
        wire::open_session(session, &self.config)
    }

    fn input_sample_rate(&self) -> u32 {
        RATE
    }

    /// The model listens continuously to decide when to speak.
    fn needs_continuous_audio(&self) -> bool {
        true
    }

    fn map_event(&mut self, event: &Value) -> Action {
        match event["type"].as_str().unwrap_or_default() {
            "session.updated" => Action::Ready,
            "input_audio_buffer.speech_started" => Action::Interrupt { response_id: None },
            // Spoken turns are added the same way, with audio as their content.
            "conversation.item.added" if is_typed(&event["item"]) => Action::TextAccepted,
            _ => match wire::common_action(event) {
                Action::Error(error) => Action::Error(ServerError {
                    fatal: error
                        .code
                        .as_deref()
                        .is_some_and(|code| FATAL_ERRORS.contains(&code)),
                    ..error
                }),
                action => action,
            },
        }
    }

    fn append_audio(&self, pcm: &Pcm) -> Value {
        wire::append_audio(pcm)
    }

    fn playback_ack(&self, _: &str, _: u64) -> Option<Value> {
        None
    }

    /// Cancelling names no reply, so once this one is finished it could only
    /// hit the next.
    fn stop_reply(&self, _: &str, generated: bool) -> Option<Value> {
        (!generated).then(|| json!({"type": "response.cancel"}))
    }

    fn close_session(&self) -> Option<Value> {
        None
    }

    fn heartbeat(&self) -> Option<Value> {
        None
    }

    fn text_input(&self) -> Result<TextEncoder, TextUnavailable> {
        Ok(create_message)
    }
}

fn is_typed(item: &Value) -> bool {
    item["role"] == "user"
        && item["content"]
            .as_array()
            .is_some_and(|parts| parts.iter().any(|part| part["type"] == "input_text"))
}

/// The server adds the message without answering it. Asking for an answer in
/// the middle of a call is not documented and still needs a live check.
fn create_message(text: &str, reply: bool) -> Vec<Value> {
    let mut events = vec![json!({"type": "conversation.item.create", "item": {
        "type": "message",
        "role": "user",
        "content": [{"type": "input_text", "text": text}],
    }})];
    if reply {
        events.push(json!({"type": "response.create"}));
    }
    events
}
