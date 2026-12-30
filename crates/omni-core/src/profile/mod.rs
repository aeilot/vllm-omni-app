//! Model profiles translate between wire events and session actions. Nothing
//! outside this module needs to know a wire event name.

mod fish;
mod minicpm;
mod qwen3;
mod wire;

pub use fish::FishRealtime;
pub use minicpm::MiniCpmNative;
pub use qwen3::Qwen3Vad;
pub use wire::{accepted_input_modes, acknowledged_playback};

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
    /// Words the reply is about to speak. They can run ahead of its audio.
    ReplyText {
        response_id: Option<String>,
        text: String,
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
    /// The server added typed text to the conversation.
    TextAccepted,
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

/// The defaults follow vLLM-Omni. Hosted backends override what they lack.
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

    /// Whether the server needs audio at all times to notice that the user has
    /// finished. Muting then uploads silence instead of nothing.
    fn needs_continuous_audio(&self) -> bool {
        false
    }

    /// How often to acknowledge audio while it plays. `None` acknowledges only
    /// when a queue ends.
    fn ack_interval_ms(&self) -> Option<u64> {
        None
    }

    /// Tells the server what the user heard. `None` if it keeps track itself.
    fn playback_ack(&self, response_id: &str, played_ms: u64) -> Option<Value> {
        Some(wire::playback_ack(response_id, played_ms))
    }

    /// Asks the server to end a reply and drop its queued audio. The flag says
    /// whether the server already finished generating it. `None` if there is nothing
    /// to ask. Unlike `response.cancel`, the default stays valid after
    /// generation finishes.
    fn stop_reply(&self, response_id: &str, _generated: bool) -> Option<Value> {
        Some(wire::clear_output(response_id))
    }

    /// Asks the server to end the session and confirm it. `None` if closing the
    /// socket is the only way to end one.
    fn close_session(&self) -> Option<Value> {
        Some(wire::close_session())
    }

    /// Keeps an idle session from expiring. `None` if sessions do not expire.
    fn heartbeat(&self) -> Option<Value> {
        Some(wire::heartbeat())
    }

    /// Returns the encoder for typed input, or why it cannot be offered.
    fn text_input(&self) -> Result<TextEncoder, TextUnavailable> {
        Err(TextUnavailable::Unverified)
    }
}

/// Encodes typed text as events to send in order. The flag says whether the
/// model should answer it now.
pub type TextEncoder = fn(&str, bool) -> Vec<Value>;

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
