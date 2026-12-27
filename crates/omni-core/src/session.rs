use crate::audio::{Pcm, Rendered};
use crate::playback::{ChunkId, NowPlaying, Playback, PlaybackId};
use crate::profile::{Action, Profile};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
pub enum Input {
    ServerEvent(Value),
    /// Microphone audio at the profile's input sample rate.
    Captured(Pcm),
    SetMuted(bool),
    /// Answers [`Output::Decode`]. `pcm` is `None` if decoding failed.
    Decoded {
        id: ChunkId,
        pcm: Option<Pcm>,
    },
    /// Cumulative audio rendered so far from a live queue.
    PlaybackProgress {
        id: PlaybackId,
        rendered: Rendered,
    },
    /// The final report for a queue, sent once after it empties or stops.
    PlaybackEnded {
        id: PlaybackId,
        rendered: Rendered,
    },
}

/// Work for the host, to be carried out in the order returned.
#[derive(Debug, Clone, PartialEq)]
pub enum Output {
    /// Write this event to the socket.
    Send(Value),
    /// Decode a chunk and answer with [`Input::Decoded`].
    Decode {
        id: ChunkId,
        format: String,
        bytes: Vec<u8>,
    },
    /// Append audio to the player's queue. A new `id` never arrives while the
    /// previous queue is live: it has ended, or a [`Output::Stop`] came first.
    Play {
        id: PlaybackId,
        pcm: Pcm,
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
    /// Generation and playback are both over. Sent at most once per reply, and
    /// never for an interrupted one.
    ReplyCompleted {
        response_id: String,
    },
    ReplyInterrupted {
        response_id: String,
    },
    Anomaly(Anomaly),
}

/// Something worth recording in a trace. None of these carry content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Anomaly {
    /// Audio without a response ID cannot be checked for staleness. It joins
    /// the newest open reply, or is dropped if there is none.
    UnidentifiedAudio {
        assigned_to: Option<String>,
    },
    /// Audio arrived after the server said the reply had no more.
    AudioAfterEnd {
        response_id: String,
    },
    UndecodableAudio {
        response_id: String,
    },
    /// Microphone audio had the wrong sample rate and was not sent.
    CaptureRateMismatch {
        expected: u32,
        actual: u32,
    },
}

/// One conversation over one connection.
pub struct Session {
    profile: Box<dyn Profile + Send>,
    playback: Playback,
    ready: bool,
    muted: bool,
}

impl Session {
    pub fn new(profile: impl Profile + Send + 'static) -> Self {
        Self {
            profile: Box::new(profile),
            playback: Playback::default(),
            ready: false,
            muted: false,
        }
    }

    /// Whether captured audio is being uploaded. Interruptions and replies do
    /// not affect it: the server needs to hear the user speak over a reply.
    pub fn microphone_upload_enabled(&self) -> bool {
        self.ready && !self.muted
    }

    pub fn now_playing(&self) -> Option<NowPlaying> {
        self.playback.now_playing()
    }

    #[must_use = "the host must carry out every output"]
    pub fn handle(&mut self, input: Input) -> Vec<Output> {
        let mut out = Vec::new();
        match input {
            Input::ServerEvent(event) => {
                let action = self.profile.map_event(&event);
                self.apply(action, &mut out);
            }
            Input::Captured(pcm) => self.capture(&pcm, &mut out),
            Input::SetMuted(muted) => self.muted = muted,
            Input::Decoded { id, pcm } => self.playback.decoded(&id, pcm, &mut out),
            Input::PlaybackProgress { id, rendered } => self.playback.progress(&id, rendered),
            Input::PlaybackEnded { id, rendered } => {
                let acknowledge = self.playback.ended(&id, rendered, &mut out);
                let played_ms = rendered.as_millis();
                if acknowledge && played_ms > 0 {
                    let ack = self.profile.playback_ack(&id.response_id, played_ms);
                    out.push(Output::Send(ack));
                }
            }
        }
        out
    }

    fn apply(&mut self, action: Action, out: &mut Vec<Output>) {
        match action {
            Action::Ready => self.ready = true,
            Action::ReplyStarted { response_id } => {
                if let Some(id) = response_id {
                    self.playback.open(&id);
                }
            }
            Action::ReplyAudio { response_id, audio } => {
                let identified = response_id.is_some();
                let target = self.resolve(response_id);
                if !identified {
                    out.push(Output::Anomaly(Anomaly::UnidentifiedAudio {
                        assigned_to: target.clone(),
                    }));
                }
                if let Some(id) = target {
                    self.playback.push_audio(&id, audio, out);
                }
            }
            Action::ReplyAudioEnded { response_id } => {
                if let Some(id) = self.resolve(response_id) {
                    self.playback.end_audio(&id, out);
                }
            }
            Action::ReplyGenerated { response_id } => {
                if let Some(id) = self.resolve(response_id) {
                    self.playback.end_generation(&id, out);
                }
            }
            Action::Interrupt { response_id } => match response_id {
                Some(id) => self.playback.interrupt(&id, out),
                None => self.playback.interrupt_all(out),
            },
            Action::Ignore => {}
        }
    }

    fn resolve(&self, response_id: Option<String>) -> Option<String> {
        response_id.or_else(|| self.playback.latest_open().map(str::to_owned))
    }

    fn capture(&self, pcm: &Pcm, out: &mut Vec<Output>) {
        if !self.microphone_upload_enabled() || pcm.samples.is_empty() {
            return;
        }
        let expected = self.profile.input_sample_rate();
        if pcm.sample_rate != expected {
            out.push(Output::Anomaly(Anomaly::CaptureRateMismatch {
                expected,
                actual: pcm.sample_rate,
            }));
            return;
        }
        out.push(Output::Send(self.profile.append_audio(pcm)));
    }
}
