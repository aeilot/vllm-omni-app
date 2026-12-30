use crate::Endpoint;
use crate::audio::{Pcm, Rendered};
use crate::playback::{ChunkId, NowPlaying, Playback, PlaybackId};
use crate::profile::{Action, Profile, ServerError, TextEncoder, TextUnavailable};
use serde_json::Value;
use url::Url;

#[derive(Debug, Clone, PartialEq)]
pub enum Input {
    /// The socket opened.
    Connected,
    ServerEvent(Value),
    /// The socket failed or timed out. Nothing more can be sent.
    Disconnected(Disconnect),
    /// Time to keep the session alive.
    Heartbeat,
    /// The user ended the conversation.
    Close,
    /// Microphone audio at the profile's input sample rate. Keep it coming
    /// while muted, since some servers need silence in its place.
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
    /// The server accepted the session. Input is possible from here on, except
    /// for text if `text_input` says why not.
    Ready {
        text_input: Result<(), TextUnavailable>,
    },
    /// The session is over and the socket can be closed. Always the last output.
    Ended(End),
    /// The server refused one operation. The conversation continues.
    ServerError(ServerError),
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
    /// Words of a reply, in order. They can run ahead of what was heard, and an
    /// interrupted reply gets no more of them.
    ReplyText {
        response_id: String,
        text: String,
    },
    /// Generation and playback are both over. Sent at most once per reply, and
    /// never for an interrupted one.
    ReplyCompleted {
        response_id: String,
    },
    ReplyInterrupted {
        response_id: String,
    },
    /// The server confirmed that typed text joined this conversation. Not every
    /// backend does.
    TextAccepted,
    /// The text was not sent, and nothing was interrupted.
    TextRejected(TextUnavailable),
    Anomaly(Anomaly),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Until the server accepts the session.
    Connecting,
    Ready,
    /// Waiting for the server to confirm that the user closed the session.
    Closing,
    Ended,
}

/// Why a session ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum End {
    ClosedByUser,
    ClosedByServer {
        reason: Option<String>,
    },
    /// The server refused the session or could not continue it.
    Failed(ServerError),
    Disconnected(Disconnect),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Disconnect {
    /// No connection could be made.
    Unreachable {
        detail: String,
    },
    /// The server did not accept the session in time.
    HandshakeTimedOut,
    Lost {
        detail: String,
    },
    /// The connection is too slow to carry what is being sent.
    Backlogged,
    /// The server sent something that is not a JSON event.
    InvalidEvent,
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
    phase: Phase,
    muted: bool,
    /// Samples uploaded since the last complete input unit.
    partial_unit: usize,
}

impl Session {
    pub fn new(profile: impl Profile + Send + 'static) -> Self {
        Self {
            profile: Box::new(profile),
            playback: Playback::default(),
            phase: Phase::Connecting,
            muted: false,
            partial_unit: 0,
        }
    }

    /// Where to connect for this session's profile.
    pub fn url(&self, endpoint: &Endpoint) -> Url {
        endpoint.with_query(&self.profile.query())
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// Whether captured audio is being uploaded. Interruptions and replies do
    /// not affect it: the server needs to hear the user speak over a reply.
    pub fn microphone_upload_enabled(&self) -> bool {
        self.phase == Phase::Ready && !self.muted
    }

    /// Whether the text composer can be used, or why not.
    pub fn text_input(&self) -> Result<(), TextUnavailable> {
        self.text_encoder().map(drop)
    }

    fn text_encoder(&self) -> Result<TextEncoder, TextUnavailable> {
        let encode = self.profile.text_input()?;
        if self.phase != Phase::Ready {
            return Err(TextUnavailable::NotReady);
        }
        Ok(encode)
    }

    pub fn now_playing(&self) -> Option<NowPlaying> {
        self.playback.now_playing()
    }

    #[must_use = "the host must carry out every output"]
    pub fn handle(&mut self, input: Input) -> Vec<Output> {
        let mut out = Vec::new();
        if self.phase == Phase::Ended {
            return out;
        }
        match input {
            Input::Connected => out.push(Output::Send(self.profile.open_session())),
            Input::ServerEvent(event) => {
                let action = self.profile.map_event(&event);
                self.apply(action, &mut out);
            }
            Input::Disconnected(cause) => self.end(End::Disconnected(cause), &mut out),
            Input::Heartbeat => {
                if self.phase == Phase::Ready {
                    out.extend(self.profile.heartbeat().map(Output::Send));
                }
            }
            Input::Close => self.close(&mut out),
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
                    out.extend(ack.map(Output::Send));
                }
            }
            Input::PlaybackEnded { id, rendered } => {
                let acknowledge = self.playback.ended(&id, rendered, &mut out);
                let played_ms = rendered.as_millis();
                if acknowledge && played_ms > 0 && self.phase == Phase::Ready {
                    let ack = self.profile.playback_ack(&id.response_id, played_ms);
                    out.extend(ack.map(Output::Send));
                }
            }
        }
        out
    }

    fn apply(&mut self, action: Action, out: &mut Vec<Output>) {
        if self.phase == Phase::Closing && !matches!(action, Action::Closed { .. }) {
            return; // The user has left. Only the confirmation matters now.
        }
        match action {
            Action::Ready => {
                if self.phase == Phase::Connecting {
                    self.phase = Phase::Ready;
                    out.push(Output::Ready {
                        text_input: self.text_input(),
                    });
                }
            }
            // Before the session opens, no error leaves anything to continue.
            Action::Error(error) if error.fatal || self.phase == Phase::Connecting => {
                self.end(End::Failed(error), out);
            }
            Action::Error(error) => out.push(Output::ServerError(error)),
            Action::Closed { reason } => self.end(End::ClosedByServer { reason }, out),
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
            Action::ReplyText { response_id, text } => {
                if let Some(id) = self.resolve(response_id) {
                    self.playback.open(&id);
                    if self.playback.is_open(&id) && !text.is_empty() {
                        out.push(Output::ReplyText {
                            response_id: id,
                            text,
                        });
                    }
                }
            }
            Action::TextAccepted => out.push(Output::TextAccepted),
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

    fn close(&mut self, out: &mut Vec<Output>) {
        match self.phase {
            Phase::Ready => {
                let Some(request) = self.profile.close_session() else {
                    return self.end(End::ClosedByUser, out);
                };
                self.playback.interrupt_all(out);
                self.phase = Phase::Closing;
                out.push(Output::Send(request));
            }
            Phase::Connecting => self.end(End::ClosedByUser, out),
            Phase::Closing | Phase::Ended => {}
        }
    }

    fn end(&mut self, end: End, out: &mut Vec<Output>) {
        self.playback.interrupt_all(out);
        // However the socket goes away after the user closes, they asked for it.
        let end = match self.phase {
            Phase::Closing => End::ClosedByUser,
            _ => end,
        };
        self.phase = Phase::Ended;
        out.push(Output::Ended(end));
    }

    fn resolve(&self, response_id: Option<String>) -> Option<String> {
        response_id.or_else(|| self.playback.latest_open().map(str::to_owned))
    }

    fn interrupt_by_user(&mut self, out: &mut Vec<Output>) {
        // Only the newest reply can still be active on the server.
        let Some(newest) = self.playback.latest_open().map(str::to_owned) else {
            return;
        };
        let generated = self.playback.is_generated(&newest);
        self.playback.interrupt_all(out);
        let request = self.profile.stop_reply(&newest, generated);
        out.extend(request.map(Output::Send));
    }

    fn send_text(&mut self, text: &str, reply: bool, out: &mut Vec<Output>) {
        if text.trim().is_empty() {
            return;
        }
        let encode = match self.text_encoder() {
            Ok(encode) => encode,
            Err(reason) => {
                out.push(Output::TextRejected(reason));
                return;
            }
        };
        self.interrupt_by_user(out);
        out.extend(encode(text, reply).into_iter().map(Output::Send));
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
        let silenced = self.muted && self.profile.needs_continuous_audio();
        let uploads = self.microphone_upload_enabled() || silenced;
        if self.phase != Phase::Ready || !uploads || pcm.samples.is_empty() {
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
        let event = if silenced {
            self.profile.append_audio(&Pcm {
                samples: vec![0; pcm.samples.len()],
                sample_rate: expected,
            })
        } else {
            self.profile.append_audio(pcm)
        };
        out.push(Output::Send(event));
    }
}
