//! NAIA head: our own small convolutional network that answers "greeting + NAIA, or not".
use super::layers::{shift, Linear};
use super::DIM;
use crate::model::Reader;
use crate::Error;

const WIDTH: usize = 48;
const TAPS: usize = 5;
const DILATIONS: [usize; 3] = [1, 2, 4];

pub(super) struct Head {
    norm_scale: Vec<f32>,
    norm_bias: Vec<f32>,
    input: Linear,
    conv: Vec<Linear>,
    output: Linear,
}

/// History of each convolution, so that old frames are not computed again in every step.
pub(super) struct HeadState {
    history: [Vec<f32>; DILATIONS.len()],
    fresh: bool,
}

/// Older frames that influence one score.
pub(crate) const CONTEXT: usize = (TAPS - 1) * (DILATIONS[0] + DILATIONS[1] + DILATIONS[2]);

impl Head {
    pub fn read(r: &mut Reader) -> Result<Self, Error> {
        let (norm_scale, norm_bias) = (r.tensor(&[DIM])?, r.tensor(&[DIM])?);
        let input = Linear::read(r, DIM, WIDTH)?;
        let mut conv = Vec::with_capacity(DILATIONS.len());
        for _ in DILATIONS {
            let w = r.tensor(&[WIDTH, WIDTH, TAPS])?;
            let b = r.tensor(&[WIDTH])?;
            conv.push(Linear::new(TAPS * WIDTH, WIDTH, |i, o| w[(o * WIDTH + i % WIDTH) * TAPS + i / WIDTH], b));
        }
        Ok(Self { norm_scale, norm_bias, input, conv, output: Linear::read(r, WIDTH, 1)? })
    }

    pub fn state(&self) -> HeadState {
        HeadState { history: DILATIONS.map(|d| vec![0.0; ((TAPS - 1) * d + 1) * WIDTH]), fresh: true }
    }

    /// One frame of 320 values -> logit.
    #[inline(always)]
    pub fn forward<const PATH: u8>(&self, m: &mut HeadState, e: &[f32]) -> f32 {
        let mean = e.iter().sum::<f32>() / DIM as f32;
        let var = e.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / DIM as f32;
        let s = 1.0 / (var + 1e-5).sqrt();
        let mut x = [0.0f32; DIM];
        for i in 0..DIM {
            x[i] = (e[i] - mean) * s * self.norm_scale[i] + self.norm_bias[i];
        }
        let mut h = [0.0f32; WIDTH];
        self.input.forward::<PATH>(&x, &mut h, 1);
        h.iter_mut().for_each(|v| *v = v.max(0.0));
        for ((conv, history), d) in self.conv.iter().zip(&mut m.history).zip(DILATIONS) {
            if m.fresh {
                // Session start: treat the first frame as if it had been there for a long time, as the head expects.
                history.chunks_exact_mut(WIDTH).for_each(|f| f.copy_from_slice(&h));
            } else {
                shift(history, 1, WIDTH).copy_from_slice(&h);
            }
            let mut taps = [0.0f32; TAPS * WIDTH];
            for (k, t) in taps.chunks_exact_mut(WIDTH).enumerate() {
                t.copy_from_slice(&history[k * d * WIDTH..][..WIDTH]);
            }
            let mut y = [0.0f32; WIDTH];
            conv.forward::<PATH>(&taps, &mut y, 1);
            for i in 0..WIDTH {
                h[i] += y[i].max(0.0);
            }
        }
        m.fresh = false;
        let mut out = [0.0f32; 1];
        self.output.forward::<PATH>(&h, &mut out, 1);
        out[0]
    }
}
