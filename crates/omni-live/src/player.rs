use omni_core::{Input, Pcm, PlaybackId, Rendered};

/// Ticks per second. Audio moves in steps of 20 ms.
pub const TICKS: u32 = 50;

/// Plays into nothing at real-time pace. It starts at the first sample, so any
/// gap in delivery counts as an underrun.
#[derive(Default)]
pub struct Player {
    queue: Option<Queue>,
    pub underruns: u32,
}

struct Queue {
    id: PlaybackId,
    sample_rate: u32,
    queued: u64,
    rendered: u64,
    finishing: bool,
    starved: bool,
}

impl Queue {
    fn rendered(&self) -> Rendered {
        Rendered {
            frames: self.rendered,
            sample_rate: self.sample_rate,
        }
    }
}

impl Player {
    pub fn play(&mut self, id: PlaybackId, pcm: &Pcm) {
        let queue = self.queue.get_or_insert(Queue {
            id,
            sample_rate: pcm.sample_rate,
            queued: 0,
            rendered: 0,
            finishing: false,
            starved: false,
        });
        // Running dry only matters if there was more to come.
        if std::mem::take(&mut queue.starved) {
            self.underruns += 1;
        }
        queue.queued += pcm.samples.len() as u64;
    }

    pub fn finish(&mut self, id: &PlaybackId) -> Option<Input> {
        let queue = self.queue.as_mut().filter(|queue| queue.id == *id)?;
        queue.finishing = true;
        if queue.queued > 0 {
            return None;
        }
        self.end()
    }

    pub fn stop(&mut self, id: &PlaybackId) -> Option<Input> {
        self.queue.as_ref().filter(|queue| queue.id == *id)?;
        self.end()
    }

    /// Renders one tick. Returns the queue that was heard and what to report.
    pub fn tick(&mut self) -> Option<(PlaybackId, Rendered, Input)> {
        let queue = self.queue.as_mut().filter(|queue| queue.queued > 0)?;
        let wanted = u64::from(queue.sample_rate / TICKS);
        let frames = wanted.min(queue.queued);
        queue.queued -= frames;
        queue.rendered += frames;
        queue.starved = queue.queued == 0 && !queue.finishing;
        let (id, rendered) = (queue.id.clone(), queue.rendered());
        let report = if queue.queued == 0 && queue.finishing {
            self.end()?
        } else {
            let id = id.clone();
            Input::PlaybackProgress { id, rendered }
        };
        Some((id, rendered, report))
    }

    fn end(&mut self) -> Option<Input> {
        let queue = self.queue.take()?;
        Some(Input::PlaybackEnded {
            rendered: queue.rendered(),
            id: queue.id,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id() -> PlaybackId {
        PlaybackId {
            response_id: "r".into(),
            generation: 0,
        }
    }

    fn ticks(count: usize) -> Pcm {
        Pcm {
            samples: vec![1; count * 480],
            sample_rate: 24_000,
        }
    }

    fn frames(input: Option<Input>) -> u64 {
        match input {
            Some(Input::PlaybackEnded { rendered, .. }) => rendered.frames,
            other => panic!("expected the final report, got {other:?}"),
        }
    }

    #[test]
    fn discarded_audio_is_not_reported_as_heard() {
        let mut player = Player::default();
        player.play(id(), &ticks(10));
        player.tick();
        assert_eq!(frames(player.stop(&id())), 480);
        assert!(player.tick().is_none());
        assert!(player.stop(&id()).is_none(), "reported twice");
    }

    #[test]
    fn a_gap_counts_only_if_more_audio_follows() {
        let mut player = Player::default();
        player.play(id(), &ticks(1));
        player.tick();
        player.tick();
        player.play(id(), &ticks(1));
        assert_eq!(player.underruns, 1);
        player.tick();
        assert_eq!(frames(player.finish(&id())), 960);
        assert_eq!(player.underruns, 1);
    }
}
