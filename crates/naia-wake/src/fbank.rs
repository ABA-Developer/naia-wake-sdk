//! Speech features for the listener: 80 log-mel values per 10 ms of 16 kHz audio. They must match kaldi-native-fbank
//! (snip_edges = false, no dither), because the model expects exactly those features.
use std::f64::consts::PI;

pub(crate) const MEL: usize = 80;
const RATE: f64 = 16_000.0;
const SHIFT: i64 = 160; // 10 ms
const FRAME: usize = 400; // 25 ms
const FFT: usize = 512;

pub(crate) struct Fbank {
    audio: Vec<f32>, // samples still needed
    first: i64,      // index of the first sample in `audio`
    frame: i64,      // index of the next frame
    window: Vec<f32>,
    twiddle: Vec<(f32, f32)>,
    mel: Vec<(usize, Vec<f32>)>, // (first FFT bin, weights)
}

/// NaN becomes silence, and so do values close to zero: the tail of a muted filter makes the CPU 3 times slower.
pub(crate) fn clean(v: f32) -> f32 {
    if v.abs() >= 1e-15 {
        v
    } else {
        0.0
    }
}

impl Fbank {
    pub fn new() -> Self {
        let window = (0..FRAME)
            .map(|i| (0.5 - 0.5 * (2.0 * PI * i as f64 / (FRAME - 1) as f64).cos()).powf(0.85) as f32)
            .collect();
        let twiddle = (0..FFT / 2)
            .map(|k| {
                let a = -2.0 * PI * k as f64 / FFT as f64;
                (a.cos() as f32, a.sin() as f32)
            })
            .collect();
        let scale = |hz: f64| 1127.0 * (1.0 + hz / 700.0).ln();
        let (low, high) = (scale(20.0), scale(7600.0));
        let width = (high - low) / (MEL + 1) as f64;
        let mel = (0..MEL)
            .map(|m| {
                let left = low + m as f64 * width;
                let w: Vec<f32> = (0..FFT / 2)
                    .map(|i| {
                        let x = (scale(i as f64 * RATE / FFT as f64) - left) / width;
                        x.min(2.0 - x).max(0.0) as f32
                    })
                    .collect();
                let a = w.iter().position(|b| *b > 0.0).unwrap_or(0);
                let b = w.iter().rposition(|b| *b > 0.0).map_or(a, |i| i + 1);
                (a, w[a..b].to_vec())
            })
            .collect();
        Self { audio: Vec::new(), first: 0, frame: 0, window, twiddle, mel }
    }

    /// Adds 16 kHz mono audio and writes `MEL` values to `out` for every complete frame.
    pub fn push(&mut self, x: &[f32], out: &mut Vec<f32>) {
        self.audio.extend(x.iter().map(|v| clean(*v)));
        while self.start() + FRAME as i64 <= self.first + self.audio.len() as i64 {
            let mut re = [0.0f32; FFT];
            for (i, r) in re[..FRAME].iter_mut().enumerate() {
                let s = self.start() + i as i64;
                let s = if s < 0 { -s - 1 } else { s }; // the start of the recording is mirrored
                *r = self.audio[(s - self.first) as usize];
            }
            self.compute(re, out);
            self.frame += 1;
        }
        let drop = (self.start() - self.first).clamp(0, self.audio.len() as i64);
        self.audio.drain(..drop as usize);
        self.first += drop;
    }

    /// First sample read by the next frame.
    fn start(&self) -> i64 {
        self.frame * SHIFT + SHIFT / 2 - FRAME as i64 / 2
    }

    fn compute(&self, mut re: [f32; FFT], out: &mut Vec<f32>) {
        let mean = re[..FRAME].iter().sum::<f32>() / FRAME as f32;
        re[..FRAME].iter_mut().for_each(|v| *v -= mean);
        for i in (1..FRAME).rev() {
            re[i] -= 0.97 * re[i - 1];
        }
        re[0] -= 0.97 * re[0];
        re.iter_mut().zip(&self.window).for_each(|(v, w)| *v *= w);
        let mut im = [0.0f32; FFT];
        self.fft(&mut re, &mut im);
        for (a, w) in &self.mel {
            let e: f32 = w.iter().zip(re[*a..].iter().zip(&im[*a..])).map(|(b, (r, i))| b * (r * r + i * i)).sum();
            out.push(e.max(f32::EPSILON).ln());
        }
    }

    fn fft(&self, re: &mut [f32; FFT], im: &mut [f32; FFT]) {
        for i in 0..FFT {
            let j = i.reverse_bits() >> (usize::BITS - FFT.trailing_zeros());
            if i < j {
                re.swap(i, j);
                im.swap(i, j);
            }
        }
        let mut n = 2;
        while n <= FFT {
            for block in (0..FFT).step_by(n) {
                for k in 0..n / 2 {
                    let (c, s) = self.twiddle[k * (FFT / n)];
                    let (a, b) = (block + k, block + k + n / 2);
                    let (tr, ti) = (re[b] * c - im[b] * s, re[b] * s + im[b] * c);
                    (re[b], im[b]) = (re[a] - tr, im[a] - ti);
                    re[a] += tr;
                    im[a] += ti;
                }
            }
            n *= 2;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The reference values were made with kaldi-native-fbank from the same signal.
    #[test]
    fn matches_kaldi() {
        let x: Vec<f32> = (0..8000)
            .map(|i| {
                let t = i as f64 / RATE;
                (0.3 * (2.0 * PI * (200.0 + 1500.0 * t) * t).sin() + 0.1 * (2.0 * PI * 3100.0 * t).sin() + 0.02) as f32
            })
            .collect();
        let (mut f, mut y) = (Fbank::new(), Vec::new());
        // Uneven chunks, like those from a microphone.
        x.chunks(171).for_each(|c| f.push(c, &mut y));
        for line in include_str!("../../../testdata/golden/fbank.txt").lines() {
            let mut a = line.split_whitespace();
            let i: usize = a.next().unwrap().parse().unwrap();
            for (m, v) in a.enumerate() {
                let diff = (y[i * MEL + m] - v.parse::<f32>().unwrap()).abs();
                assert!(diff < 0.01, "frame {i} mel {m}: difference {diff}");
            }
        }
    }
}
