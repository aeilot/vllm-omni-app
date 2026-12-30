//! Wire encoding shared by the profiles.

use super::{Action, AudioPayload, ServerError, SessionConfig};
use crate::Pcm;
use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use serde_json::{Value, json};

const DEFAULT_OUTPUT_RATE: u32 = 24_000;

/// Errors that leave the session unusable, as classified by the Web UI.
const FATAL_ERRORS: [&str; 8] = [
    "unknown_session",
    "session_closed",
    "resource_exhausted",
    "unsupported",
    "unsupported_turn_detection",
    "server_vad_unavailable",
    "runtime_append_task_failed",
    "internal_error",
];

/// Maps the events that mean the same thing in every profile.
pub(super) fn common_action(event: &Value) -> Action {
    let response_id = response_id(event);
    match event["type"].as_str().unwrap_or_default() {
        "response.created" => Action::ReplyStarted { response_id },
        "response.output_audio.delta" | "response.audio.delta" => Action::ReplyAudio {
            response_id,
            audio: audio_payload(event),
        },
        "response.output_audio_transcript.delta" | "response.audio_transcript.delta" => {
            Action::ReplyText {
                response_id,
                text: event["delta"].as_str().unwrap_or_default().to_owned(),
            }
        }
        "response.output_audio.done" | "response.audio.done" => {
            Action::ReplyAudioEnded { response_id }
        }
        "output_audio_buffer.cleared" => Action::Interrupt { response_id },
        "response.done" if event["response"]["status"] == "cancelled" => {
            Action::Interrupt { response_id }
        }
        "response.done" => Action::ReplyGenerated { response_id },
        "error" => Action::Error(server_error(event)),
        "session.closed" | "session.expired" => Action::Closed {
            reason: event["reason"].as_str().map(str::to_owned),
        },
        _ => Action::Ignore,
    }
}

/// Errors during the handshake are flat. Later ones nest under `error`.
fn server_error(event: &Value) -> ServerError {
    let error = &event["error"];
    let code = event["code"].as_str().or_else(|| error["code"].as_str());
    let message = error
        .as_str()
        .or_else(|| error["message"].as_str())
        .or_else(|| event["message"].as_str())
        .or(code)
        .unwrap_or("Server error");
    ServerError {
        code: code.map(str::to_owned),
        message: message.to_owned(),
        fatal: code.is_some_and(|code| FATAL_ERRORS.contains(&code)),
    }
}

/// Every session starts explicitly. The server would otherwise open one with
/// default settings that races our `session.update` and can drop parts of it.
pub(super) fn duplex_query(model: &str) -> Vec<(&str, &str)> {
    vec![("duplex", "1"), ("model", model), ("autostart", "0")]
}

pub(super) fn open_session(mut session: Value, config: &SessionConfig) -> Value {
    if let Some(instructions) = &config.instructions {
        session["instructions"] = json!(instructions);
    }
    json!({"type": "session.update", "session": session})
}

pub(super) fn close_session() -> Value {
    json!({"type": "session.close"})
}

pub(super) fn heartbeat() -> Value {
    json!({"type": "session.heartbeat"})
}

pub(super) fn response_id(event: &Value) -> Option<String> {
    event["response_id"]
        .as_str()
        .or_else(|| event["response"]["id"].as_str())
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
}

/// Uploads audio in the format the session agreed on.
pub(super) fn append_audio(pcm: &Pcm) -> Value {
    json!({"type": "input_audio_buffer.append", "audio": encode_audio(pcm)})
}

pub(super) fn encode_audio(pcm: &Pcm) -> String {
    BASE64.encode(pcm.to_le_bytes())
}

pub(super) fn playback_ack(response_id: &str, played_ms: u64) -> Value {
    json!({
        "type": "playback.ack",
        "response_id": response_id,
        "item_id": format!("item_{response_id}"),
        "played_ms": played_ms,
        "committed_ms": played_ms,
    })
}

/// The reply and played time in a playback report this client sends, for a
/// trace. `None` for any other event.
pub fn acknowledged_playback(event: &Value) -> Option<(&str, u64)> {
    if event["type"] != "playback.ack" {
        return None;
    }
    Some((event["response_id"].as_str()?, event["played_ms"].as_u64()?))
}

/// The input modes a server lists when it accepts a session, for a trace.
/// `None` for any other event, or if it lists none.
pub fn accepted_input_modes(event: &Value) -> Option<Vec<&str>> {
    if event["type"] != "session.updated" {
        return None;
    }
    let modes = event["session"]["capabilities"]["input_modes"].as_array()?;
    Some(modes.iter().filter_map(Value::as_str).collect())
}

pub(super) fn clear_output(response_id: &str) -> Value {
    json!({"type": "output_audio_buffer.clear", "response_id": response_id})
}

fn audio_payload(event: &Value) -> AudioPayload {
    let Some(bytes) = event["delta"]
        .as_str()
        .and_then(|delta| BASE64.decode(delta).ok())
    else {
        return AudioPayload::Malformed;
    };
    let format = event["format"].as_str().unwrap_or("pcm16");
    if !format.eq_ignore_ascii_case("pcm16") {
        return AudioPayload::Encoded {
            format: format.to_owned(),
            bytes,
        };
    }
    let sample_rate = event["sample_rate_hz"]
        .as_u64()
        .and_then(|rate| u32::try_from(rate).ok())
        .filter(|rate| *rate > 0)
        .unwrap_or(DEFAULT_OUTPUT_RATE);
    AudioPayload::Pcm(Pcm::from_le_bytes(&bytes, sample_rate))
}
