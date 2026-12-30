use crate::player::TICKS;
use hound::{SampleFormat, WavReader};
use omni_core::Pcm;
use std::path::Path;

/// Quieter than this, about 1% of full scale, counts as silence.
const SILENCE: u16 = 327;

/// What the user says aloud in the test conversation.
pub struct Speech {
    /// "I'm taking the train to Kyoto. Tell me a long story about the city."
    pub story: Pcm,
    /// "Stop."
    pub stop: Pcm,
    /// "Where am I going, and how am I getting there?"
    pub question: Pcm,
}

impl Speech {
    /// Reads `story.wav`, `stop.wav` and `question.wav`.
    pub fn load(directory: &Path, sample_rate: u32) -> Result<Self, String> {
        let load = |name: &str| {
            let path = directory.join(name);
            read(&path, sample_rate).map_err(|error| format!("{}: {error}", path.display()))
        };
        Ok(Self {
            story: load("story.wav")?,
            stop: load("stop.wav")?,
            question: load("question.wav")?,
        })
    }
}

fn read(path: &Path, sample_rate: u32) -> Result<Pcm, String> {
    let mut reader = WavReader::open(path).map_err(|error| error.to_string())?;
    let spec = reader.spec();
    if (spec.channels, spec.bits_per_sample, spec.sample_format) != (1, 16, SampleFormat::Int)
        || spec.sample_rate != sample_rate
    {
        return Err(format!("expected mono 16-bit PCM at {sample_rate} Hz"));
    }
    let samples: Vec<i16> = reader
        .samples()
        .collect::<Result<_, _>>()
        .map_err(|error| error.to_string())?;
    let samples = trim(&samples);
    if samples.is_empty() {
        return Err("the recording is silent".into());
    }
    Ok(Pcm {
        samples: samples.to_vec(),
        sample_rate,
    })
}

/// Drops silence at both ends, so timings start and end with the voice.
fn trim(samples: &[i16]) -> &[i16] {
    let loud = |sample: &i16| sample.unsigned_abs() > SILENCE;
    match (
        samples.iter().position(loud),
        samples.iter().rposition(loud),
    ) {
        (Some(first), Some(last)) => &samples[first..=last],
        _ => &[],
    }
}

/// A microphone in a quiet room, which hears speech when given some.
pub struct Microphone {
    sample_rate: u32,
    speech: Vec<i16>,
    position: usize,
}

impl Microphone {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            sample_rate,
            speech: Vec::new(),
            position: 0,
        }
    }

    pub fn speak(&mut self, speech: &Pcm) {
        self.speech = speech.samples.clone();
        self.position = 0;
    }

    pub fn is_speaking(&self) -> bool {
        self.position < self.speech.len()
    }

    pub fn tick(&mut self) -> Pcm {
        let count = (self.sample_rate / TICKS) as usize;
        let rest = &self.speech[self.position..];
        let mut samples = rest[..count.min(rest.len())].to_vec();
        self.position += samples.len();
        samples.resize(count, 0);
        Pcm {
            samples,
            sample_rate: self.sample_rate,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_is_trimmed_only_at_the_ends() {
        assert_eq!(trim(&[0, 9, 900, 0, -900, 9]), [900, 0, -900]);
        assert!(trim(&[0, 9]).is_empty());
    }

    #[test]
    fn the_microphone_returns_to_silence_after_speech() {
        let mut microphone = Microphone::new(100);
        microphone.speak(&Pcm {
            samples: vec![1, 2, 3],
            sample_rate: 100,
        });
        assert_eq!(microphone.tick().samples, [1, 2]);
        assert!(microphone.is_speaking());
        assert_eq!(microphone.tick().samples, [3, 0]);
        assert!(!microphone.is_speaking());
        assert_eq!(microphone.tick().samples, [0, 0]);
    }
}
