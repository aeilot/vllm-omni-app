use super::{Action, Profile, wire};
use crate::Pcm;
use serde_json::{Value, json};

const INPUT_RATE: u32 = 24_000;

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
            _ => wire::reply_action(event),
        }
    }

    fn append_audio(&self, pcm: &Pcm) -> Value {
        json!({
            "type": "input_audio_buffer.append",
            "audio": wire::encode_audio(pcm),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::AudioPayload;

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
