//! Model profiles translate between wire events and session actions. Nothing
//! outside this module needs to know a wire event name.

mod minicpm;
mod qwen3;
mod wire;

pub use minicpm::MiniCpmNative;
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
    /// The server reported a problem.
    Error(ServerError),
    /// The server ended the session.
    Closed {
        reason: Option<String>,
    },
    Ignore,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerError {
    pub code: Option<String>,
    pub message: String,
    /// Whether the session is unusable. Other errors cost one operation.
    pub fatal: bool,
}

/// What the user chose for a session. Fields left out use the profile's default.
#[derive(Clone, Default)]
pub struct SessionConfig {
    pub model: Option<String>,
    pub instructions: Option<String>,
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
    /// Query parameters for the realtime endpoint.
    fn query(&self) -> Vec<(&str, &str)>;

    /// The first event on a new connection, which opens the session.
    fn open_session(&self) -> Value;

    /// Sample rate of the microphone audio this profile uploads.
    fn input_sample_rate(&self) -> u32;
    fn map_event(&mut self, event: &Value) -> Action;
    fn append_audio(&self, pcm: &Pcm) -> Value;

    /// Samples in one model input unit, if the model consumes fixed units.
    fn input_unit_samples(&self) -> Option<usize> {
        None
    }

    /// How often to acknowledge audio while it plays. `None` acknowledges only
    /// when a queue ends.
    fn ack_interval_ms(&self) -> Option<u64> {
        None
    }

    fn playback_ack(&self, response_id: &str, played_ms: u64) -> Value {
        wire::playback_ack(response_id, played_ms)
    }

    /// Asks the server to end a reply and drop its queued audio. Unlike
    /// `response.cancel`, this stays valid after generation finishes.
    fn clear_output(&self, response_id: &str) -> Value {
        wire::clear_output(response_id)
    }

    fn close_session(&self) -> Value {
        wire::close_session()
    }

    /// Keeps an idle session from expiring.
    fn heartbeat(&self) -> Value {
        wire::heartbeat()
    }

    /// Returns the encoder for typed input, or why it cannot be offered.
    fn text_input(&self) -> Result<TextEncoder, TextUnavailable> {
        Err(TextUnavailable::Unverified)
    }
}

/// Encodes typed text. The flag says whether the model should answer it now.
pub type TextEncoder = fn(&str, bool) -> Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextUnavailable {
    /// The session has not finished connecting.
    NotReady,
    /// Nobody has verified how this profile accepts text mid-session.
    Unverified,
    /// The server did not list text among its input modes.
    NotAdvertised,
    /// The server only takes text when it responds automatically.
    ManualResponses,
}
