use crate::audio::{Pcm, Rendered};
use crate::playback::{ChunkId, NowPlaying, Playback, PlaybackId};
use crate::profile::{Action, Profile, TextUnavailable};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
pub enum Input {
    ServerEvent(Value),
    /// Microphone audio at the profile's input sample rate.
    Captured(Pcm),
    SetMuted(bool),
    /// Typed input. It interrupts any pending reply first. Set `reply` to have
    /// the model answer now, or clear it to add context for a later question.
    Text {
        text: String,
        reply: bool,
    },
    /// The user asked to stop the current reply.
    Interrupt,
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
    /// The text was not sent, and nothing was interrupted.
    TextRejected(TextUnavailable),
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
    /// Samples uploaded since the last complete input unit.
    partial_unit: usize,
}

impl Session {
    pub fn new(profile: impl Profile + Send + 'static) -> Self {
        Self {
            profile: Box::new(profile),
            playback: Playback::default(),
            ready: false,
            muted: false,
            partial_unit: 0,
        }
    }

    /// Whether captured audio is being uploaded. Interruptions and replies do
    /// not affect it: the server needs to hear the user speak over a reply.
    pub fn microphone_upload_enabled(&self) -> bool {
        self.ready && !self.muted
    }

    /// Whether the text composer can be used, or why not.
    pub fn text_input(&self) -> Result<(), TextUnavailable> {
        self.profile.text_input().map(drop)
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
            Input::SetMuted(muted) => {
                if muted {
                    self.close_input_unit(&mut out);
                }
                self.muted = muted;
            }
            Input::Text { text, reply } => self.send_text(&text, reply, &mut out),
            Input::Interrupt => self.interrupt_by_user(&mut out),
            Input::Decoded { id, pcm } => self.playback.decoded(&id, pcm, &mut out),
            Input::PlaybackProgress { id, rendered } => {
                let interval = self.profile.ack_interval_ms();
                if let Some(played_ms) = self.playback.progress(&id, rendered, interval) {
                    let ack = self.profile.playback_ack(&id.response_id, played_ms);
                    out.push(Output::Send(ack));
                }
            }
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

    fn interrupt_by_user(&mut self, out: &mut Vec<Output>) {
        // Only the newest reply can still be active on the server.
        let Some(newest) = self.playback.latest_open().map(str::to_owned) else {
            return;
        };
        self.playback.interrupt_all(out);
        out.push(Output::Send(self.profile.clear_output(&newest)));
    }

    fn send_text(&mut self, text: &str, reply: bool, out: &mut Vec<Output>) {
        if text.trim().is_empty() {
            return;
        }
        let encode = match self.profile.text_input() {
            Ok(encode) => encode,
            Err(reason) => {
                out.push(Output::TextRejected(reason));
                return;
            }
        };
        self.interrupt_by_user(out);
        out.push(Output::Send(encode(text, reply)));
    }

    /// Completes a partial input unit with silence when the user mutes. The
    /// server holds a partial unit back, so the last words would otherwise wait
    /// and then run into whatever is said after unmuting.
    fn close_input_unit(&mut self, out: &mut Vec<Output>) {
        let Some(unit) = self.profile.input_unit_samples() else {
            return;
        };
        if self.microphone_upload_enabled() && self.partial_unit > 0 {
            let silence = Pcm {
                samples: vec![0; unit - self.partial_unit],
                sample_rate: self.profile.input_sample_rate(),
            };
            self.partial_unit = 0;
            out.push(Output::Send(self.profile.append_audio(&silence)));
        }
    }

    fn capture(&mut self, pcm: &Pcm, out: &mut Vec<Output>) {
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
        if let Some(unit) = self.profile.input_unit_samples() {
            self.partial_unit = (self.partial_unit + pcm.samples.len()) % unit;
        }
        out.push(Output::Send(self.profile.append_audio(pcm)));
    }
}
