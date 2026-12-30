//! Types that cross into Swift. The remote ones mirror `omni_core`, and the
//! compiler checks that they still match.

use omni_core::profile::{ServerError, TextUnavailable};
use omni_core::{Anomaly, ChunkId, Disconnect, Output, Pcm, PlaybackId, Rendered};

/// Clearer than `End` where the module name is not in view.
pub type SessionEnd = omni_core::End;

/// Where a conversation runs and which protocol it speaks.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum Backend {
    /// Fish Audio Realtime1-Mini on Fish Audio's hosted API.
    FishRealtime,
    /// Qwen3-Omni with server-side voice detection on a vLLM-Omni server.
    Qwen3Vad { address: String },
    /// MiniCPM-o 4.5 in native duplex mode on a vLLM-Omni server.
    MiniCpmNative { address: String },
}

/// What the user chose. Fields left out use the backend's default.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct Options {
    #[uniffi(default = None)]
    pub model: Option<String>,
    #[uniffi(default = None)]
    pub instructions: Option<String>,
}

/// Mono 16-bit little-endian PCM, passed as one block of bytes.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct AudioBatch {
    pub data: Vec<u8>,
    pub sample_rate: u32,
}

impl From<AudioBatch> for Pcm {
    fn from(audio: AudioBatch) -> Self {
        Self::from_le_bytes(&audio.data, audio.sample_rate)
    }
}

impl From<Pcm> for AudioBatch {
    fn from(pcm: Pcm) -> Self {
        Self {
            data: pcm.to_le_bytes(),
            sample_rate: pcm.sample_rate,
        }
    }
}

/// Work for the app, to be carried out in the order received.
#[derive(Clone, PartialEq, uniffi::Enum)]
pub enum Event {
    /// The conversation can begin. Text can be sent unless `text_unavailable`
    /// says why not.
    Ready {
        text_unavailable: Option<TextUnavailable>,
    },
    /// The conversation is over. Always the last event.
    Ended {
        end: SessionEnd,
    },
    /// The server refused one operation. The conversation continues.
    ServerProblem {
        error: ServerError,
    },
    /// Decode a chunk and answer with `finish_decoding`.
    Decode {
        id: ChunkId,
        format: String,
        data: Vec<u8>,
    },
    /// Append audio to the player's queue. A new `id` never arrives while the
    /// previous queue is live: it has ended, or a `Stop` came first.
    Play {
        id: PlaybackId,
        audio: AudioBatch,
    },
    /// No more audio follows. Play what is queued, then report its end.
    Finish {
        id: PlaybackId,
    },
    /// Drop queued audio now and report what was rendered. Ignore this if the
    /// queue already ended.
    Stop {
        id: PlaybackId,
    },
    /// Words of a reply. They can run ahead of what was heard.
    ReplyText {
        response_id: String,
        text: String,
    },
    /// The reply was generated and played to its end.
    ReplyCompleted {
        response_id: String,
    },
    ReplyInterrupted {
        response_id: String,
    },
    /// The server confirmed that typed text joined the conversation. Not every
    /// backend does.
    TextAccepted,
    /// The text was not sent, and nothing was interrupted.
    TextRejected {
        reason: TextUnavailable,
    },
    /// Something worth recording in a trace. It contains nothing that was said.
    Irregularity {
        anomaly: Anomaly,
    },
}

impl Event {
    /// Returns `None` for what the app has no part in.
    pub(crate) fn from_output(output: Output) -> Option<Self> {
        Some(match output {
            Output::Send(_) => return None,
            Output::Ready { text_input } => Self::Ready {
                text_unavailable: text_input.err(),
            },
            Output::Ended(end) => Self::Ended { end },
            Output::ServerError(error) => Self::ServerProblem { error },
            Output::Decode { id, format, bytes } => Self::Decode {
                id,
                format,
                data: bytes,
            },
            Output::Play { id, pcm } => Self::Play {
                id,
                audio: pcm.into(),
            },
            Output::Finish { id } => Self::Finish { id },
            Output::Stop { id } => Self::Stop { id },
            Output::ReplyText { response_id, text } => Self::ReplyText { response_id, text },
            Output::ReplyCompleted { response_id } => Self::ReplyCompleted { response_id },
            Output::ReplyInterrupted { response_id } => Self::ReplyInterrupted { response_id },
            Output::TextAccepted => Self::TextAccepted,
            Output::TextRejected(reason) => Self::TextRejected { reason },
            Output::Anomaly(anomaly) => Self::Irregularity { anomaly },
        })
    }
}

#[uniffi::remote(Record)]
pub struct PlaybackId {
    pub response_id: String,
    pub generation: u64,
}

#[uniffi::remote(Record)]
pub struct ChunkId {
    pub playback: PlaybackId,
    pub index: u64,
}

#[uniffi::remote(Record)]
pub struct Rendered {
    pub frames: u64,
    pub sample_rate: u32,
}

#[uniffi::remote(Record)]
pub struct ServerError {
    pub code: Option<String>,
    pub message: String,
    pub fatal: bool,
}

#[uniffi::remote(Enum)]
pub enum TextUnavailable {
    NotReady,
    Unverified,
    NotAdvertised,
    ManualResponses,
}

#[uniffi::remote(Enum)]
pub enum SessionEnd {
    ClosedByUser,
    ClosedByServer { reason: Option<String> },
    Failed(ServerError),
    Disconnected(Disconnect),
}

#[uniffi::remote(Enum)]
pub enum Disconnect {
    Unreachable { detail: String },
    HandshakeTimedOut,
    Lost { detail: String },
    Backlogged,
    InvalidEvent,
}

#[uniffi::remote(Enum)]
pub enum Anomaly {
    UnidentifiedAudio { assigned_to: Option<String> },
    AudioAfterEnd { response_id: String },
    UndecodableAudio { response_id: String },
    CaptureRateMismatch { expected: u32, actual: u32 },
}
