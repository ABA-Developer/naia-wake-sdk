//! Splits the microphone stream into utterances for the detection log, using sound energy and detector scores.
use std::collections::VecDeque;
use std::time::Duration;

/// A sound counts as speech when it is this many times (10 dB) above the background noise.
const SPEECH_RATIO: f32 = 3.2;
/// Lower limit of the threshold, so that small sounds in a very quiet room do not become utterances.
const MIN_THRESHOLD: f32 = 0.0006;
/// Audio devices sometimes send pure zeros; that is not room noise.
const NO_SIGNAL: f32 = 1e-5;
/// Rise of the noise estimate per second (3 dB). Slow, so that speech is not mistaken for noise.
const FLOOR_RISE: f32 = 1.41;
const END_QUIET: Duration = Duration::from_secs(1);
const MAX_LENGTH: Duration = Duration::from_secs(20);
/// Anything shorter than this is just a click or a tap.
const MIN_VOICED: Duration = Duration::from_millis(200);
/// A score comes out 140 to 380 ms after its audio. The energy is delayed by this much to keep the two aligned.
const SCORE_LAG: Duration = Duration::from_millis(400);

/// One finished utterance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Utterance {
    /// How long ago the utterance started.
    pub age: Duration,
    /// Highest score, 0 to 1.
    pub score: f32,
    pub detected: bool,
}

#[derive(Default)]
struct Open {
    length: Duration,
    voiced: Duration,
    quiet: Duration,
    score: f32,
    detected: bool,
}

pub struct SpeechTracker {
    noise_floor: f32,
    delayed: VecDeque<(f32, Duration)>,
    delay: Duration,
    open: Option<Open>,
}

impl SpeechTracker {
    pub fn new() -> Self {
        Self { noise_floor: f32::INFINITY, delayed: VecDeque::new(), delay: Duration::ZERO, open: None }
    }

    /// Takes one chunk of audio: its RMS and duration, plus the highest score and any detection that came out while
    /// it was processed.
    pub fn push(&mut self, rms: f32, duration: Duration, score: f32, detected: bool) -> Option<Utterance> {
        if detected {
            // A wake phrase too quiet to open an utterance must still be logged.
            self.open.get_or_insert_with(Open::default);
        }
        if let Some(open) = &mut self.open {
            open.score = open.score.max(score);
            open.detected |= detected;
        }
        self.delayed.push_back((rms, duration));
        self.delay += duration;
        let mut done = None;
        while let Some(&(rms, duration)) = self.delayed.front().filter(|(_, d)| self.delay - *d >= SCORE_LAG) {
            self.delayed.pop_front();
            self.delay -= duration;
            done = done.or(self.advance(rms, duration));
        }
        done
    }

    /// Closes the utterance that is still open. Call it when the microphone stops.
    pub fn finish(&mut self) -> Option<Utterance> {
        let open = self.open.take()?;
        (open.detected || open.voiced >= MIN_VOICED).then_some(Utterance {
            age: open.length + self.delay,
            score: open.score,
            detected: open.detected,
        })
    }

    fn advance(&mut self, rms: f32, duration: Duration) -> Option<Utterance> {
        let loud = rms > (self.noise_floor * SPEECH_RATIO).max(MIN_THRESHOLD);
        if rms > NO_SIGNAL {
            self.noise_floor = rms.min(self.noise_floor * FLOOR_RISE.powf(duration.as_secs_f32()));
        }
        if loud {
            self.open.get_or_insert_with(Open::default);
        }
        let open = self.open.as_mut()?;
        open.length += duration;
        if loud {
            open.voiced += duration;
            open.quiet = Duration::ZERO;
        } else {
            open.quiet += duration;
        }
        if open.quiet >= END_QUIET || open.length >= MAX_LENGTH {
            return self.finish();
        }
        None
    }
}

#[cfg(test)]
mod tests;
