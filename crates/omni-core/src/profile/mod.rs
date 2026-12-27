//! Model profiles translate between wire events and session actions. Nothing
//! outside this module needs to know a wire event name.

mod qwen3;

pub use qwen3::Qwen3Vad;

use crate::Pcm;
use serde_json::Value;

/// What a server event means to the session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// The session accepted its configuration and can take input.
    Ready,
    ReplyStarted {
        response_id: Option<String>,
    },
    ReplyAudio {
        response_id: Option<String>,
        audio: AudioPayload,
    },
    /// No more audio will follow for this reply.
    ReplyAudioEnded {
        response_id: Option<String>,
    },
    /// Generation finished. Playback may continue for seconds.
    ReplyGenerated {
        response_id: Option<String>,
    },
    /// Stop the named reply, or everything pending when no reply is named.
    Interrupt {
        response_id: Option<String>,
    },
    Ignore,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioPayload {
    Pcm(Pcm),
    /// A container format for the host to decode.
    Encoded {
        format: String,
        bytes: Vec<u8>,
    },
    /// The payload was missing or was not valid base64.
    Malformed,
}

pub trait Profile {
    /// Sample rate of the microphone audio this profile uploads.
    fn input_sample_rate(&self) -> u32;
    fn map_event(&mut self, event: &Value) -> Action;
    fn append_audio(&self, pcm: &Pcm) -> Value;
    fn playback_ack(&self, response_id: &str, played_ms: u64) -> Value;
}
