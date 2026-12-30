//! Decides which reply may use the player, and which audio is stale.

use crate::audio::{Pcm, Rendered};
use crate::profile::AudioPayload;
use crate::session::{Anomaly, Output};
use std::collections::{HashSet, VecDeque};

/// Names one lifetime of the player's queue. Playback batches, stop commands
/// and player reports all carry it, so a delayed callback cannot be mistaken
/// for progress on a later reply.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PlaybackId {
    pub response_id: String,
    pub generation: u64,
}

/// Names one chunk handed to the host for decoding.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ChunkId {
    pub playback: PlaybackId,
    pub index: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NowPlaying {
    pub id: PlaybackId,
    /// Latest progress report, if any arrived yet.
    pub rendered: Option<Rendered>,
}

#[derive(Debug, PartialEq, Eq)]
enum Stage {
    /// Nothing sent to the player yet.
    Waiting,
    Playing,
    /// The player knows the queue is complete and will report when it empties.
    Finishing,
    Finished,
}

#[derive(Debug)]
enum Chunk {
    Ready(Pcm),
    Decoding(u64),
}

#[derive(Debug)]
struct Reply {
    id: PlaybackId,
    /// Audio not yet sent to the player, in server order.
    chunks: VecDeque<Chunk>,
    next_chunk: u64,
    stage: Stage,
    audio_ended: bool,
    generated: bool,
    rendered: Option<Rendered>,
    acked_ms: u64,
}

impl Reply {
    fn holds_player(&self) -> bool {
        matches!(self.stage, Stage::Playing | Stage::Finishing)
    }
}

#[derive(Debug, Default)]
pub(crate) struct Playback {
    next_generation: u64,
    /// Open replies in the order the server started them.
    replies: VecDeque<Reply>,
    /// Interrupted or completed responses. Kept for the whole session because
    /// queued events and decodes can outlive `response.done`.
    closed: HashSet<String>,
    /// Queues told to stop that have not sent their final report.
    stopping: HashSet<PlaybackId>,
}

impl Playback {
    pub fn latest_open(&self) -> Option<&str> {
        self.replies.back().map(|r| r.id.response_id.as_str())
    }

    pub fn is_open(&self, response_id: &str) -> bool {
        self.position(response_id).is_some()
    }

    /// Whether the server finished generating this open reply.
    pub fn is_generated(&self, response_id: &str) -> bool {
        self.position(response_id)
            .is_some_and(|index| self.replies[index].generated)
    }

    pub fn now_playing(&self) -> Option<NowPlaying> {
        self.replies
            .iter()
            .find(|r| r.holds_player())
            .map(|r| NowPlaying {
                id: r.id.clone(),
                rendered: r.rendered,
            })
    }

    pub fn open(&mut self, response_id: &str) {
        self.reply(response_id);
    }

    /// Finds or creates the reply. Returns `None` once it has closed.
    fn reply(&mut self, response_id: &str) -> Option<&mut Reply> {
        if self.closed.contains(response_id) {
            return None;
        }
        let index = match self.position(response_id) {
            Some(index) => index,
            None => {
                let generation = self.next_generation;
                self.next_generation += 1;
                self.replies.push_back(Reply {
                    id: PlaybackId {
                        response_id: response_id.to_owned(),
                        generation,
                    },
                    chunks: VecDeque::new(),
                    next_chunk: 0,
                    stage: Stage::Waiting,
                    audio_ended: false,
                    generated: false,
                    rendered: None,
                    acked_ms: 0,
                });
                self.replies.len() - 1
            }
        };
        self.replies.get_mut(index)
    }

    fn position(&self, response_id: &str) -> Option<usize> {
        self.replies
            .iter()
            .position(|r| r.id.response_id == response_id)
    }

    fn position_of(&self, id: &PlaybackId) -> Option<usize> {
        self.replies.iter().position(|r| r.id == *id)
    }

    pub fn push_audio(&mut self, response_id: &str, audio: AudioPayload, out: &mut Vec<Output>) {
        let Some(reply) = self.reply(response_id) else {
            return; // Late audio for a closed reply.
        };
        if reply.audio_ended {
            out.push(Output::Anomaly(Anomaly::AudioAfterEnd {
                response_id: response_id.to_owned(),
            }));
            return;
        }
        match audio {
            AudioPayload::Pcm(pcm) if pcm.samples.is_empty() => {}
            AudioPayload::Pcm(pcm) => reply.chunks.push_back(Chunk::Ready(pcm)),
            AudioPayload::Encoded { format, bytes } => {
                let index = reply.next_chunk;
                reply.next_chunk += 1;
                reply.chunks.push_back(Chunk::Decoding(index));
                out.push(Output::Decode {
                    id: ChunkId {
                        playback: reply.id.clone(),
                        index,
                    },
                    format,
                    bytes,
                });
            }
            AudioPayload::Malformed => out.push(Output::Anomaly(Anomaly::UndecodableAudio {
                response_id: response_id.to_owned(),
            })),
        }
        self.advance(out);
    }

    /// `pcm` is `None` when the host could not decode the chunk.
    pub fn decoded(&mut self, id: &ChunkId, pcm: Option<Pcm>, out: &mut Vec<Output>) {
        let Some(index) = self.position_of(&id.playback) else {
            return; // The queue was invalidated while the decode was running.
        };
        let chunks = &mut self.replies[index].chunks;
        let Some(slot) = chunks
            .iter()
            .position(|c| matches!(c, Chunk::Decoding(i) if *i == id.index))
        else {
            return;
        };
        match pcm {
            Some(pcm) => chunks[slot] = Chunk::Ready(pcm),
            None => {
                chunks.remove(slot);
                out.push(Output::Anomaly(Anomaly::UndecodableAudio {
                    response_id: id.playback.response_id.clone(),
                }));
            }
        }
        self.advance(out);
    }

    pub fn end_audio(&mut self, response_id: &str, out: &mut Vec<Output>) {
        if let Some(reply) = self.reply(response_id) {
            reply.audio_ended = true;
            self.advance(out);
        }
    }

    pub fn end_generation(&mut self, response_id: &str, out: &mut Vec<Output>) {
        if let Some(reply) = self.reply(response_id) {
            reply.audio_ended = true;
            reply.generated = true;
            self.advance(out);
        }
    }

    /// Closes one reply without touching any other.
    pub fn interrupt(&mut self, response_id: &str, out: &mut Vec<Output>) {
        if let Some(index) = self.position(response_id) {
            self.close_interrupted(index, out);
            self.advance(out);
        } else {
            // Also covers a cancellation that overtakes the reply it names.
            self.closed.insert(response_id.to_owned());
        }
    }

    pub fn interrupt_all(&mut self, out: &mut Vec<Output>) {
        while !self.replies.is_empty() {
            self.close_interrupted(0, out);
        }
    }

    fn close_interrupted(&mut self, index: usize, out: &mut Vec<Output>) {
        let Some(reply) = self.replies.remove(index) else {
            return;
        };
        if reply.holds_player() {
            self.stopping.insert(reply.id.clone());
            out.push(Output::Stop {
                id: reply.id.clone(),
            });
        }
        self.closed.insert(reply.id.response_id.clone());
        out.push(Output::ReplyInterrupted {
            response_id: reply.id.response_id,
        });
    }

    /// Records progress. Returns the position to acknowledge once at least
    /// `ack_interval_ms` has played since the last one.
    pub fn progress(
        &mut self,
        id: &PlaybackId,
        rendered: Rendered,
        ack_interval_ms: Option<u64>,
    ) -> Option<u64> {
        let index = self.position_of(id)?;
        let reply = &mut self.replies[index];
        reply.rendered = Some(rendered);
        let played_ms = rendered.as_millis();
        if played_ms < reply.acked_ms + ack_interval_ms? {
            return None;
        }
        reply.acked_ms = played_ms;
        Some(played_ms)
    }

    /// Settles a queue's final report. Returns whether to acknowledge it, which
    /// happens once per queue.
    pub fn ended(&mut self, id: &PlaybackId, rendered: Rendered, out: &mut Vec<Output>) -> bool {
        if self.stopping.remove(id) {
            return true;
        }
        let Some(index) = self
            .position_of(id)
            .filter(|index| self.replies[*index].holds_player())
        else {
            return false;
        };
        if self.replies[index].stage == Stage::Finishing {
            self.replies[index].rendered = Some(rendered);
            self.replies[index].stage = Stage::Finished;
        } else {
            // The player gave up its queue unasked, for example because the
            // audio device went away. The rest of the reply cannot be heard.
            let reply = self.replies.remove(index).expect("index is in range");
            self.closed.insert(reply.id.response_id.clone());
            out.push(Output::ReplyInterrupted {
                response_id: reply.id.response_id,
            });
        }
        self.advance(out);
        true
    }

    /// Gives the player whatever it can take now, then retires finished replies.
    fn advance(&mut self, out: &mut Vec<Output>) {
        let next = self
            .replies
            .iter()
            .position(Reply::holds_player)
            .or_else(|| self.replies.iter().position(|r| !r.chunks.is_empty()));
        if let Some(index) = next {
            let reply = &mut self.replies[index];
            // Stop at the first chunk still decoding so audio stays in order.
            while let Some(Chunk::Ready(_)) = reply.chunks.front() {
                if let Some(Chunk::Ready(pcm)) = reply.chunks.pop_front() {
                    reply.stage = Stage::Playing;
                    out.push(Output::Play {
                        id: reply.id.clone(),
                        pcm,
                    });
                }
            }
            if reply.stage == Stage::Playing && reply.audio_ended && reply.chunks.is_empty() {
                reply.stage = Stage::Finishing;
                out.push(Output::Finish {
                    id: reply.id.clone(),
                });
            }
        }

        let closed = &mut self.closed;
        self.replies.retain(|reply| {
            let done = reply.generated && reply.chunks.is_empty() && !reply.holds_player();
            if done {
                closed.insert(reply.id.response_id.clone());
                out.push(Output::ReplyCompleted {
                    response_id: reply.id.response_id.clone(),
                });
            }
            !done
        });
    }
}
