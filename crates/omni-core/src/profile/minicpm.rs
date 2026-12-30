use super::{Action, Profile, SessionConfig, TextEncoder, TextUnavailable, wire};
use crate::Pcm;
use serde_json::{Value, json};

const INPUT_RATE: u32 = 16_000;
const DEFAULT_MODEL: &str = "openbmb/MiniCPM-o-4_5";

/// MiniCPM-o 4.5 in native duplex mode (`minicpm-native`).
///
/// The model decides when to listen or speak and sends no speech onset, so the
/// user stops a reply through [`crate::Input::Interrupt`] or by typing.
pub struct MiniCpmNative {
    config: SessionConfig,
    text_input: Result<(), TextUnavailable>,
}

impl Default for MiniCpmNative {
    fn default() -> Self {
        Self::new(SessionConfig::default())
    }
}

impl MiniCpmNative {
    pub fn new(config: SessionConfig) -> Self {
        Self {
            config,
            text_input: Err(TextUnavailable::NotReady),
        }
    }

    fn negotiate(&mut self, event: &Value) {
        let session = &event["session"];
        let accepts_text = session["capabilities"]["input_modes"]
            .as_array()
            .is_some_and(|modes| modes.iter().any(|mode| mode == "append_text"));
        self.text_input = if !accepts_text {
            Err(TextUnavailable::NotAdvertised)
        } else if session["extra_body"]["auto_response"].as_bool() == Some(false) {
            Err(TextUnavailable::ManualResponses)
        } else {
            Ok(())
        };
    }
}

impl Profile for MiniCpmNative {
    fn query(&self) -> Vec<(&str, &str)> {
        wire::duplex_query(self.config.model.as_deref().unwrap_or(DEFAULT_MODEL))
    }

    fn open_session(&self) -> Value {
        let session = json!({
            "modalities": ["audio", "text"],
            "voice": "default",
            "extra_body": {"auto_response": true},
        });
        wire::open_session(session, &self.config)
    }

    fn input_sample_rate(&self) -> u32 {
        INPUT_RATE
    }

    /// The model consumes audio in one-second units.
    fn input_unit_samples(&self) -> Option<usize> {
        Some(INPUT_RATE as usize)
    }

    /// Once a session has sent one acknowledgement, the server pauses a reply
    /// that runs two units ahead of the latest one. Waiting for the end of
    /// playback could therefore stall a long reply while the user is muted.
    fn ack_interval_ms(&self) -> Option<u64> {
        Some(250)
    }

    fn map_event(&mut self, event: &Value) -> Action {
        match event["type"].as_str().unwrap_or_default() {
            "session.updated" => {
                self.negotiate(event);
                Action::Ready
            }
            "response.speak" => Action::ReplyStarted {
                response_id: wire::response_id(event),
            },
            _ => match wire::common_action(event) {
                // Clears only answer our own, which already stopped playback.
                // Without an ID this one may arrive during the next reply.
                Action::Interrupt { response_id: None } => Action::Ignore,
                action => action,
            },
        }
    }

    fn append_audio(&self, pcm: &Pcm) -> Value {
        json!({
            "type": "input_audio_buffer.append",
            "audio": wire::encode_audio(pcm),
            "format": "pcm16",
            "sample_rate_hz": INPUT_RATE,
        })
    }

    fn text_input(&self) -> Result<TextEncoder, TextUnavailable> {
        self.text_input.map(|()| append_text as TextEncoder)
    }
}

fn append_text(text: &str, reply: bool) -> Vec<Value> {
    let mut event = json!({"type": "input.text.append", "text": text});
    if !reply {
        event["force_listen"] = json!(true);
    }
    vec![event]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn negotiated(session: Value) -> Result<(), TextUnavailable> {
        let mut profile = MiniCpmNative::default();
        let event = json!({"type": "session.updated", "session": session});
        assert_eq!(profile.map_event(&event), Action::Ready);
        profile.text_input().map(drop)
    }

    #[test]
    fn text_needs_the_advertised_mode_and_automatic_responses() {
        let both = json!(["append_audio_chunk", "append_text"]);
        assert_eq!(
            MiniCpmNative::default().text_input().map(drop),
            Err(TextUnavailable::NotReady)
        );
        assert_eq!(
            negotiated(json!({"capabilities": {"input_modes": ["append_audio_chunk"]}})),
            Err(TextUnavailable::NotAdvertised)
        );
        assert_eq!(
            negotiated(json!({"capabilities": {"input_modes": both},
                "extra_body": {"auto_response": false}})),
            Err(TextUnavailable::ManualResponses)
        );
        assert_eq!(
            negotiated(json!({"capabilities": {"input_modes": both}})),
            Ok(())
        );
    }

    /// The MiniCPM half of the Web UI's "MiniCPM mapping stays unchanged".
    #[test]
    fn speech_onset_is_ignored() {
        let speech = json!({"type": "input_audio_buffer.speech_started", "item_id": "next"});
        assert_eq!(MiniCpmNative::default().map_event(&speech), Action::Ignore);
    }
}
