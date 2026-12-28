//! Shared session core for the vLLM-Omni realtime client.
//!
//! [`Session`] is a synchronous state machine. The host feeds it [`Input`]s
//! (server events, microphone audio, player reports) and carries out the
//! [`Output`]s it returns, in order. It owns no socket, thread, clock or audio
//! device, so every timing case can be replayed deterministically.

mod audio;
mod endpoint;
mod playback;
pub mod profile;
mod session;

pub use audio::{Pcm, Rendered};
pub use endpoint::{Endpoint, EndpointError};
pub use playback::{ChunkId, NowPlaying, PlaybackId};
pub use session::{Anomaly, Disconnect, End, Input, Output, Phase, Session};
