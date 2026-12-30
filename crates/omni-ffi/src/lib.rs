//! Exposes a running conversation to Swift.
//!
//! The app pulls [`Event`]s one at a time and carries them out in order. It
//! reports back through the methods of [`Conversation`], which never block.

mod types;

pub use types::{AudioBatch, Backend, Event, Options};

use omni_client::{ApiKey, Timing, Trace, run};
use omni_core::profile::{FishRealtime, MiniCpmNative, Profile, Qwen3Vad, SessionConfig};
use omni_core::{ChunkId, Endpoint, Input, Output, PlaybackId, Rendered};
use std::sync::{Arc, PoisonError};
use tokio::runtime::Builder;
use tokio::sync::{Mutex, mpsc};

uniffi::setup_scaffolding!();

/// Why a conversation could not even be started.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Error)]
pub enum StartError {
    /// The address is malformed, or not a `ws`, `wss`, `http` or `https` one.
    InvalidAddress,
    /// Only a server on this device may be reached without encryption.
    InsecureAddress,
    /// The address contains a user name or password.
    AddressContainsCredentials,
    /// The key is empty or has characters that no key contains.
    InvalidApiKey,
    /// The system refused to start another thread.
    OutOfResources,
}

impl std::fmt::Display for StartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::InvalidAddress => "the server address is not valid",
            Self::InsecureAddress => "a server on another device needs an encrypted address",
            Self::AddressContainsCredentials => "the address must not contain a password",
            Self::InvalidApiKey => "the API key is empty or has invalid characters",
            Self::OutOfResources => "the system is out of resources",
        })
    }
}

impl std::error::Error for StartError {}

impl From<omni_core::EndpointError> for StartError {
    fn from(error: omni_core::EndpointError) -> Self {
        use omni_core::EndpointError::*;
        match error {
            Malformed | UnsupportedScheme => Self::InvalidAddress,
            InsecureRemote => Self::InsecureAddress,
            ContainsCredentials => Self::AddressContainsCredentials,
        }
    }
}

/// One conversation over one connection.
///
/// It ends when either side closes it, or when the app releases it.
#[derive(uniffi::Object)]
pub struct Conversation {
    address: String,
    input_sample_rate: u32,
    inputs: mpsc::UnboundedSender<Input>,
    events: Mutex<mpsc::UnboundedReceiver<Output>>,
    trace: Arc<std::sync::Mutex<Trace>>,
}

#[uniffi::export]
impl Conversation {
    /// Starts connecting. Success or failure arrives as an event.
    ///
    /// `api_key` goes to this backend only, and only over an encrypted
    /// connection.
    #[uniffi::constructor]
    pub fn connect(
        backend: Backend,
        options: Options,
        api_key: Option<String>,
    ) -> Result<Arc<Self>, StartError> {
        let config = SessionConfig {
            model: options.model,
            instructions: options.instructions,
        };
        match backend {
            Backend::FishRealtime => Self::start(
                FishRealtime::ADDRESS,
                FishRealtime::new(config),
                api_key.as_deref(),
            ),
            Backend::Qwen3Vad { address } => {
                Self::start(&address, Qwen3Vad::new(config), api_key.as_deref())
            }
            Backend::MiniCpmNative { address } => {
                Self::start(&address, MiniCpmNative::new(config), api_key.as_deref())
            }
        }
    }

    /// The server's address, to show before the microphone starts.
    pub fn address(&self) -> String {
        self.address.clone()
    }

    /// The sample rate that `send_audio` expects.
    pub fn input_sample_rate(&self) -> u32 {
        self.input_sample_rate
    }

    /// Waits for the next event. Returns nothing once the conversation is over
    /// and every event has been delivered. Call it from one place only, since
    /// each event is delivered once.
    pub async fn next_event(&self) -> Option<Event> {
        let mut events = self.events.lock().await;
        loop {
            // The client writes `Output::Send` to the socket itself.
            if let Some(event) = Event::from_output(events.recv().await?) {
                return Some(event);
            }
        }
    }

    /// Uploads microphone audio. Batches of 20 to 100 ms work well.
    pub fn send_audio(&self, audio: AudioBatch) {
        self.send(Input::Captured(audio.into()));
    }

    /// Audio passed to `send_audio` after this call is not uploaded while muted.
    /// Keep passing it: some servers need silence in its place, or they never
    /// notice that the user has finished speaking.
    pub fn set_muted(&self, muted: bool) {
        self.send(Input::SetMuted(muted));
    }

    /// Stops any reply and sends typed text. `wants_answer` asks the model to
    /// answer it now. Otherwise it is context for what comes next.
    pub fn send_text(&self, text: String, wants_answer: bool) {
        self.send(Input::Text {
            text,
            reply: wants_answer,
        });
    }

    /// Stops the current reply because the user asked to.
    pub fn stop_reply(&self) {
        self.send(Input::Interrupt);
    }

    /// Answers `Event::Decode`. Pass no audio if decoding failed.
    pub fn finish_decoding(&self, id: ChunkId, audio: Option<AudioBatch>) {
        self.send(Input::Decoded {
            id,
            pcm: audio.map(Into::into),
        });
    }

    /// Reports how much of a live queue was rendered so far.
    pub fn report_progress(&self, id: PlaybackId, rendered: Rendered) {
        self.send(Input::PlaybackProgress { id, rendered });
    }

    /// Reports the final count for a queue, once after it empties or stops.
    /// Leave out frames that were discarded.
    pub fn report_ended(&self, id: PlaybackId, rendered: Rendered) {
        self.send(Input::PlaybackEnded { id, rendered });
    }

    /// The timing of the conversation so far, as a JSON array of events. It has
    /// numbers and fixed names only: nothing that was said, no key, no address,
    /// and `r1`, `r2` and so on in place of the server's IDs.
    pub fn trace(&self) -> String {
        let trace = self.trace.lock().unwrap_or_else(PoisonError::into_inner);
        serde_json::Value::from(trace.events()).to_string()
    }

    /// Ends the conversation. `Event::Ended` follows.
    pub fn close(&self) {
        self.send(Input::Close);
    }
}

impl Conversation {
    fn start(
        address: &str,
        profile: impl Profile + Send + 'static,
        api_key: Option<&str>,
    ) -> Result<Arc<Self>, StartError> {
        let endpoint = Endpoint::parse(address)?;
        let api_key = api_key
            .map(ApiKey::new)
            .transpose()
            .map_err(|_| StartError::InvalidApiKey)?;
        let (inputs, input_queue) = mpsc::unbounded_channel();
        let (output_queue, events) = mpsc::unbounded_channel();
        let trace = Arc::new(std::sync::Mutex::new(Trace::new()));
        let recorder = trace.clone();
        let conversation = Self {
            address: endpoint.to_string(),
            input_sample_rate: profile.input_sample_rate(),
            inputs,
            events: Mutex::new(events),
            trace,
        };
        let runtime = Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| StartError::OutOfResources)?;
        // A thread of its own, so nothing the app does can hold up a stop.
        std::thread::Builder::new()
            .name("omni-conversation".into())
            .spawn(move || {
                runtime.block_on(run(
                    &endpoint,
                    api_key,
                    profile,
                    Timing::default(),
                    input_queue,
                    output_queue,
                    Some(&recorder),
                ));
            })
            .map_err(|_| StartError::OutOfResources)?;
        Ok(Arc::new(conversation))
    }

    /// Fails only once the conversation is over, which the events report.
    fn send(&self, input: Input) {
        let _ = self.inputs.send(input);
    }
}
