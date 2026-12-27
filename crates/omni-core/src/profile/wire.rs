//! Wire encoding shared by the profiles.

use super::{Action, AudioPayload};
use crate::Pcm;
use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use serde_json::{Value, json};

const DEFAULT_OUTPUT_RATE: u32 = 24_000;

/// Maps the reply lifecycle events that mean the same thing in every profile.
pub(super) fn reply_action(event: &Value) -> Action {
    let response_id = response_id(event);
    match event["type"].as_str().unwrap_or_default() {
        "response.created" => Action::ReplyStarted { response_id },
        "response.output_audio.delta" | "response.audio.delta" => Action::ReplyAudio {
            response_id,
            audio: audio_payload(event),
        },
        "response.output_audio.done" | "response.audio.done" => {
            Action::ReplyAudioEnded { response_id }
        }
        "output_audio_buffer.cleared" => Action::Interrupt { response_id },
        "response.done" if event["response"]["status"] == "cancelled" => {
            Action::Interrupt { response_id }
        }
        "response.done" => Action::ReplyGenerated { response_id },
        _ => Action::Ignore,
    }
}

pub(super) fn response_id(event: &Value) -> Option<String> {
    event["response_id"]
        .as_str()
        .or_else(|| event["response"]["id"].as_str())
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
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
