//! Streaming windowed-sinc resampler. The result matches `LinearResample` in Kaldi (6 zero crossings, cutoff at 0.99
//! times the lowest Nyquist frequency), because the model expects it. Plain linear interpolation shifts the scores.
use std::f64::consts::PI;

use crate::fbank::clean;

const ZEROS: f64 = 6.0;

pub(crate) struct Resampler {
    step_in: usize,  // input samples per unit
    step_out: usize, // output samples per unit
    taps: Vec<(i64, Vec<f32>)>,
    hold: i64, // window width in units of 1 / (input rate x output rate)
    keep: Vec<f32>,
    first: i64, // index of the first sample in `keep`
    next: i64,  // index of the next output sample
}

fn gcd(a: usize, b: usize) -> usize {
    if b == 0 {
        a
    } else {
        gcd(b, a % b)
    }
}

impl Resampler {
    pub fn new(from: u32, to: u32) -> Self {
        let (from, to) = (from as usize, to as usize);
        let g = gcd(from, to);
        let (step_in, step_out) = (from / g, to / g);
        let cutoff = f64::from(0.99f32 * 0.5 * from.min(to) as f32);
        let width = ZEROS / (2.0 * cutoff);
        let taps = (0..step_out)
            .map(|i| {
                let t = i as f64 / to as f64;
                let (a, b) = (((t - width) * from as f64).ceil() as i64, ((t + width) * from as f64).floor() as i64);
                let w = (a..=b).map(|j| {
                    let d = j as f64 / from as f64 - t;
                    let window =
                        if d.abs() < width { 0.5 * (1.0 + (2.0 * PI * cutoff / ZEROS * d).cos()) } else { 0.0 };
                    let sinc = if d != 0.0 { (2.0 * PI * cutoff * d).sin() / (PI * d) } else { 2.0 * cutoff };
                    (sinc * window / from as f64) as f32
                });
                (a, w.collect())
            })
            .collect();
        let hold = (width * (g * step_in * step_out) as f64).floor() as i64;
        Self { step_in, step_out, taps, hold, keep: Vec::new(), first: 0, next: 0 }
    }

    pub fn push(&mut self, x: &[f32], out: &mut Vec<f32>) {
        self.keep.extend(x.iter().map(|v| clean(*v)));
        let total = self.first + self.keep.len() as i64;
        let ready = total * self.step_out as i64 - self.hold;
        while self.next * (self.step_in as i64) < ready {
            let (a, w) = self.window(self.next);
            let skip = (self.first - a).max(0); // silence is assumed before the start of the recording
            let from = (a + skip - self.first) as usize;
            out.push(w[skip as usize..].iter().zip(&self.keep[from..]).map(|(w, v)| w * v).sum());
            self.next += 1;
        }
        let drop = (self.window(self.next).0 - self.first).clamp(0, self.keep.len() as i64);
        self.keep.drain(..drop as usize);
        self.first += drop;
    }

    fn window(&self, k: i64) -> (i64, &[f32]) {
        let (unit, i) = (k / self.step_out as i64, (k % self.step_out as i64) as usize);
        (self.taps[i].0 + unit * self.step_in as i64, &self.taps[i].1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The reference values were made with `LinearResampler` in sherpa-onnx 2.0.4 from the same signal. Each line = the
    /// input rate, then the result at 16 kHz.
    #[test]
    fn matches_sherpa_onnx() {
        let golden = include_str!("../../../testdata/golden/resample.txt");
        assert_eq!(golden.lines().count(), 3);
        for line in golden.lines() {
            let mut a = line.split_whitespace();
            let rate: u32 = a.next().unwrap().parse().unwrap();
            let want: Vec<f32> = a.map(|v| v.parse().unwrap()).collect();
            let x: Vec<f32> = (0..rate / 20)
                .map(|i| {
                    let t = f64::from(i) / f64::from(rate);
                    let sweep = 0.3 * (2.0 * PI * (200.0 + 20_000.0 * t) * t).sin();
                    (sweep + 0.1 * (2.0 * PI * 3100.0 * t).sin() + 0.02) as f32
                })
                .collect();
            for chunk in [1, 171, x.len()] {
                let (mut r, mut got) = (Resampler::new(rate, 16_000), Vec::new());
                x.chunks(chunk).for_each(|c| r.push(c, &mut got));
                assert_eq!(got.len(), want.len(), "{rate} Hz, chunk {chunk}");
                let diff = got.iter().zip(&want).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
                assert!(diff < 1e-6, "{rate} Hz, chunk {chunk}: difference {diff}");
            }
        }
    }
}
