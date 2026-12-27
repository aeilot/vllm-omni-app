use super::{Action, AudioPayload, Profile};
use crate::Pcm;
use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use serde_json::{Value, json};

const INPUT_RATE: u32 = 24_000;
const DEFAULT_OUTPUT_RATE: u32 = 24_000;

/// Qwen3-Omni with server-side voice activity detection (`qwen3-turn --vad`).
#[derive(Debug)]
pub struct Qwen3Vad {
    /// Follows the turn detection the server accepted, not what was requested.
    interrupt_on_speech: bool,
}

impl Default for Qwen3Vad {
    fn default() -> Self {
        Self {
            interrupt_on_speech: true,
        }
    }
}

impl Qwen3Vad {
    fn accept_turn_detection(&mut self, event: &Value) {
        let session = &event["session"];
        // An absent field leaves the setting alone. An explicit null disables it.
        let Some(detection) = session["audio"]["input"]
            .get("turn_detection")
            .or_else(|| session.get("turn_detection"))
        else {
            return;
        };
        let detects_speech = matches!(
            detection["type"].as_str(),
            Some("server_vad" | "semantic_vad")
        );
        self.interrupt_on_speech =
            detects_speech && detection["interrupt_response"].as_bool() != Some(false);
    }
}

impl Profile for Qwen3Vad {
    fn input_sample_rate(&self) -> u32 {
        INPUT_RATE
    }

    fn map_event(&mut self, event: &Value) -> Action {
        let response_id = event["response_id"]
            .as_str()
            .or_else(|| event["response"]["id"].as_str())
            .filter(|id| !id.is_empty())
            .map(str::to_owned);
        match event["type"].as_str().unwrap_or_default() {
            "session.created" => {
                self.accept_turn_detection(event);
                Action::Ignore
            }
            "session.updated" => {
                self.accept_turn_detection(event);
                Action::Ready
            }
            // The server has nothing left to cancel once generation finishes,
            // so speech onset is the only signal that stops queued audio.
            "input_audio_buffer.speech_started" if self.interrupt_on_speech => {
                Action::Interrupt { response_id: None }
            }
            "output_audio_buffer.cleared" => Action::Interrupt { response_id },
            "response.done" if event["response"]["status"] == "cancelled" => {
                Action::Interrupt { response_id }
            }
            "response.done" => Action::ReplyGenerated { response_id },
            "response.created" => Action::ReplyStarted { response_id },
            "response.output_audio.delta" | "response.audio.delta" => Action::ReplyAudio {
                response_id,
                audio: audio_payload(event),
            },
            "response.output_audio.done" | "response.audio.done" => {
                Action::ReplyAudioEnded { response_id }
            }
            _ => Action::Ignore,
        }
    }

    fn append_audio(&self, pcm: &Pcm) -> Value {
        json!({
            "type": "input_audio_buffer.append",
            "audio": BASE64.encode(pcm.to_le_bytes()),
        })
    }

    fn playback_ack(&self, response_id: &str, played_ms: u64) -> Value {
        json!({
            "type": "playback.ack",
            "response_id": response_id,
            "item_id": format!("item_{response_id}"),
            "played_ms": played_ms,
            "committed_ms": played_ms,
        })
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Ports "Qwen speech interruption follows accepted turn detection".
    #[test]
    fn speech_interrupts_only_while_the_server_accepts_it() {
        let speech = json!({"type": "input_audio_buffer.speech_started", "item_id": "next"});
        let interrupt = Action::Interrupt { response_id: None };
        let updated = |detection: Value| {
            json!({"type": "session.updated",
                "session": {"audio": {"input": {"turn_detection": detection}}}})
        };
        let mut qwen = Qwen3Vad::default();
        assert_eq!(qwen.map_event(&speech), interrupt);

        qwen.map_event(&updated(
            json!({"type": "server_vad", "interrupt_response": false}),
        ));
        assert_eq!(qwen.map_event(&speech), Action::Ignore);

        qwen.map_event(&updated(
            json!({"type": "server_vad", "interrupt_response": true}),
        ));
        assert_eq!(qwen.map_event(&speech), interrupt);

        // An update that does not mention turn detection changes nothing.
        qwen.map_event(&json!({"type": "session.updated", "session": {}}));
        assert_eq!(qwen.map_event(&speech), interrupt);

        qwen.map_event(&updated(Value::Null));
        assert_eq!(qwen.map_event(&speech), Action::Ignore);
    }

    #[test]
    fn malformed_audio_is_reported_instead_of_played() {
        let mut qwen = Qwen3Vad::default();
        for event in [
            json!({"type": "response.output_audio.delta", "response_id": "r", "delta": "%"}),
            json!({"type": "response.output_audio.delta", "response_id": "r"}),
        ] {
            let Action::ReplyAudio { audio, .. } = qwen.map_event(&event) else {
                panic!("expected audio");
            };
            assert_eq!(audio, AudioPayload::Malformed);
        }
    }
}
