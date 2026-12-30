use std::fmt;

/// Mono 16-bit PCM.
#[derive(Clone, PartialEq, Eq)]
pub struct Pcm {
    pub samples: Vec<i16>,
    pub sample_rate: u32,
}

impl Pcm {
    /// Reads little-endian samples. A trailing half sample is dropped.
    pub fn from_le_bytes(bytes: &[u8], sample_rate: u32) -> Self {
        let (pairs, _) = bytes.as_chunks::<2>();
        let samples = pairs.iter().map(|pair| i16::from_le_bytes(*pair)).collect();
        Self {
            samples,
            sample_rate,
        }
    }

    pub fn to_le_bytes(&self) -> Vec<u8> {
        self.samples.iter().flat_map(|s| s.to_le_bytes()).collect()
    }
}

/// Omits the samples, so debug output never contains conversation audio.
impl fmt::Debug for Pcm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Pcm({} @ {} Hz)", self.samples.len(), self.sample_rate)
    }
}

/// Audio that left the player, excluding anything discarded from its queue.
///
/// The rate is the one `frames` was counted at. A player that resamples may
/// count at either rate as long as the two fields agree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rendered {
    pub frames: u64,
    pub sample_rate: u32,
}

impl Rendered {
    /// Rounds to the nearest millisecond, like the Web UI's `Math.round`.
    pub fn as_millis(self) -> u64 {
        let rate = u64::from(self.sample_rate);
        if rate == 0 {
            return 0;
        }
        (self.frames * 1000 + rate / 2) / rate
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rendered_time_rounds_to_the_nearest_millisecond() {
        let millis = |frames| {
            Rendered {
                frames,
                sample_rate: 24_000,
            }
            .as_millis()
        };
        assert_eq!(millis(128), 5); // 5.33 ms
        assert_eq!(millis(11), 0); // 0.46 ms
        assert_eq!(millis(12), 1); // 0.5 ms
        assert_eq!(millis(24_000), 1000);
    }
}
