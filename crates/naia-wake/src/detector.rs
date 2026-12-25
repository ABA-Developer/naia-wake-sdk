//! One audio stream from start to end: convert the sample rate, compute features and scores, then decide whether a wake
//! phrase was spoken.
use std::time::Duration;

use crate::engine::{State, HOP, MEL, OUT, WINDOW};
use crate::fbank::Fbank;
use crate::resample::Resampler;
use crate::{Config, Error, Model, Sensitivity};

const RATE: u32 = 16_000;
const FRAME_MS: u64 = 40;
/// The start of a session is ignored, as the head expects.
const WARMUP_FRAMES: u64 = 8;
/// Normal float audio stays far below this. PCM16 that was never divided by 32768 exceeds it at once.
const MAX_AMPLITUDE: f32 = 8.0;

/// One detected wake phrase.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct Detection {
    /// Position in the audio stream where the score crossed the threshold, counted from the first audio received.
    pub at: Duration,
    /// How confident the model was at that moment, 0 to 1.
    pub score: f32,
}

/// Detector for one audio stream.
pub struct Detector {
    model: Model,
    threshold: f32, // logit
    cooldown_frames: u64,
    resampler: Option<(u32, Resampler)>,
    pcm: Vec<f32>,
    audio: Vec<f32>,
    fbank: Fbank,
    features: Vec<f32>,
    state: State,
    frame: u64,
    last_hit: Option<u64>,
    armed: bool, // the score has dropped since the last detection
    peak: f32,   // highest logit since `take_peak`
}

impl Detector {
    /// Creates a detector. This is cheap: the model weights are shared, not copied.
    pub fn new(model: &Model, config: Config) -> Self {
        let threshold = match config.sensitivity {
            Sensitivity::Normal => model.0.threshold_normal,
            Sensitivity::High => model.0.threshold_high,
            Sensitivity::Threshold(p) => {
                let p = if p.is_nan() { 0.5 } else { p.clamp(0.01, 0.99) };
                (p / (1.0 - p)).ln()
            }
        };
        Self {
            model: model.clone(),
            threshold,
            cooldown_frames: u64::try_from(config.cooldown.as_millis()).unwrap_or(u64::MAX).div_ceil(FRAME_MS),
            resampler: None,
            pcm: Vec::new(),
            audio: Vec::new(),
            fbank: Fbank::new(),
            features: Vec::new(),
            state: model.0.engine.state(),
            frame: 0,
            last_hit: None,
            armed: true,
            peak: f32::NEG_INFINITY,
        }
    }

    /// Takes mono float audio (-1 to 1) and returns the wake phrases detected in it.
    ///
    /// Chunks can be any size. If the call fails, its audio is ignored and the detector stays usable. If clients choose
    /// the sample rate, limit them to common rates: a rate such as 191,999 Hz needs a 10 MB table.
    pub fn push(&mut self, samples: &[f32], sample_rate: u32) -> Result<Vec<Detection>, Error> {
        check_rate(sample_rate)?;
        if samples.iter().any(|v| v.abs() > MAX_AMPLITUDE) {
            return Err(Error::SamplesOutOfRange);
        }
        Ok(self.run(samples, sample_rate, |v| v))
    }

    /// Same as [`push`](Self::push), for 16-bit PCM.
    pub fn push_i16(&mut self, samples: &[i16], sample_rate: u32) -> Result<Vec<Detection>, Error> {
        check_rate(sample_rate)?;
        Ok(self.run(samples, sample_rate, |v| f32::from(v) / 32_768.0))
    }

    /// Highest score (0 to 1) since the last call. Useful for meters and logs.
    pub fn take_peak(&mut self) -> f32 {
        probability(std::mem::replace(&mut self.peak, f32::NEG_INFINITY))
    }

    /// Starts over, like a new detector. Use this when the audio stream was interrupted.
    pub fn reset(&mut self) {
        self.resampler = None;
        self.fbank = Fbank::new();
        self.features.clear();
        self.state = self.model.0.engine.state();
        self.frame = 0;
        self.last_hit = None;
        self.armed = true;
        self.peak = f32::NEG_INFINITY;
    }

    /// Works through the audio one second at a time, so that a long recording in one call does not pile up in memory.
    fn run<T: Copy>(&mut self, samples: &[T], sample_rate: u32, float: impl Fn(T) -> f32) -> Vec<Detection> {
        let mut hits = Vec::new();
        let mut pcm = std::mem::take(&mut self.pcm);
        for part in samples.chunks(sample_rate as usize) {
            pcm.clear();
            pcm.extend(part.iter().map(|v| float(*v)));
            self.feed(&pcm, sample_rate);
            while let Some(scores) = self.next_scores() {
                for logit in scores {
                    hits.extend(self.decide(logit));
                }
            }
        }
        self.pcm = pcm;
        hits
    }

    /// Audio -> 16 kHz -> features waiting for the listener.
    fn feed(&mut self, samples: &[f32], sample_rate: u32) {
        if sample_rate == RATE {
            self.resampler = None;
            self.fbank.push(samples, &mut self.features);
            return;
        }
        if self.resampler.as_ref().is_none_or(|(hz, _)| *hz != sample_rate) {
            self.resampler = Some((sample_rate, Resampler::new(sample_rate, RATE)));
        }
        if let Some((_, r)) = &mut self.resampler {
            self.audio.clear();
            r.push(samples, &mut self.audio);
            self.fbank.push(&self.audio, &mut self.features);
        }
    }

    /// One step of the listener and the heads, if there are enough features.
    fn next_scores(&mut self) -> Option<[f32; OUT]> {
        let window = self.features.get(..WINDOW * MEL)?;
        let scores = self.model.0.step(&mut self.state, window);
        self.features.drain(..HOP * MEL);
        Some(scores)
    }

    /// Fires once per wake phrase, when the score crosses the threshold.
    fn decide(&mut self, logit: f32) -> Option<Detection> {
        self.frame += 1;
        if self.frame <= WARMUP_FRAMES {
            return None;
        }
        self.peak = self.peak.max(logit);
        if logit > self.threshold {
            if self.armed && self.last_hit.is_none_or(|f| self.frame - f >= self.cooldown_frames) {
                self.armed = false;
                self.last_hit = Some(self.frame);
                return Some(Detection { at: Duration::from_millis(self.frame * FRAME_MS), score: probability(logit) });
            }
        } else {
            self.armed = true;
        }
        None
    }
}

fn check_rate(sample_rate: u32) -> Result<(), Error> {
    if (8_000..=192_000).contains(&sample_rate) {
        Ok(())
    } else {
        Err(Error::UnsupportedSampleRate(sample_rate))
    }
}

fn probability(logit: f32) -> f32 {
    1.0 / (1.0 + (-logit).exp())
}

#[cfg(test)]
mod tests;
