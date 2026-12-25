//! Basic layers. Data is stored as `[time][frequency][channel]`.
use super::kernel::{accumulate, PANEL};
use super::math::fma;
use super::D;
use crate::model::Reader;
use crate::Error;

/// y = x W + b. The weights are rearranged into panels of 16 outputs once, at load time.
pub(super) struct Linear {
    pub n: usize,
    pub m: usize,
    w: Vec<f32>,
    b: Vec<f32>,
}

impl Linear {
    /// `w(i, o)` = weight from input i to output o.
    pub fn new(n: usize, m: usize, w: impl Fn(usize, usize) -> f32, mut b: Vec<f32>) -> Self {
        let panels = m.div_ceil(PANEL);
        let mut packed = vec![0.0; panels * n * PANEL];
        for o in 0..m {
            for i in 0..n {
                packed[(o / PANEL * n + i) * PANEL + o % PANEL] = w(i, o);
            }
        }
        b.resize(panels * PANEL, 0.0);
        Self { n, m, w: packed, b }
    }

    pub fn read(r: &mut Reader, n: usize, m: usize) -> Result<Self, Error> {
        let w = r.tensor(&[n, m])?;
        Ok(Self::new(n, m, |i, o| w[i * m + o], r.tensor(&[m])?))
    }

    /// `M` rows at once; `sx` and `sy` = distance between rows.
    #[inline(always)]
    fn block<const PATH: u8, const M: usize>(&self, x: &[f32], sx: usize, y: &mut [f32], sy: usize) {
        assert!(x.len() >= (M - 1) * sx + self.n && y.len() >= (M - 1) * sy + self.m);
        for p in 0..self.m.div_ceil(PANEL) {
            let (w, b) = (&self.w[p * self.n * PANEL..][..self.n * PANEL], &self.b[p * PANEL..][..PANEL]);
            let mut acc = [[0.0f32; PANEL]; M];
            // SAFETY: the length of `x` is checked above, `w` and `b` are sliced to exactly what the kernel reads, and
            // `Engine::step` only picks paths that this CPU supports.
            unsafe { accumulate::<PATH, M>(self.n, x.as_ptr(), sx, w.as_ptr(), b.as_ptr(), &mut acc) };
            let (o, len) = (p * PANEL, PANEL.min(self.m - p * PANEL));
            for (m, row) in acc.iter().enumerate() {
                let y = &mut y[m * sy + o..];
                // A full panel is copied with a fixed length; without this branch every row calls memcpy.
                if len == PANEL {
                    y[..PANEL].copy_from_slice(row);
                } else {
                    y[..len].copy_from_slice(&row[..len]);
                }
            }
        }
    }

    #[inline(never)]
    pub fn forward<const PATH: u8>(&self, x: &[f32], y: &mut [f32], rows: usize) {
        let (n, m) = (self.n, self.m);
        let mut t = 0;
        while t < rows {
            let (x, y) = (&x[t * n..], &mut y[t * m..]);
            t += match rows - t {
                1 => {
                    self.block::<PATH, 1>(x, n, y, m);
                    1
                }
                2 | 3 => {
                    self.block::<PATH, 2>(x, n, y, m);
                    2
                }
                4 | 5 => {
                    self.block::<PATH, 4>(x, n, y, m);
                    4
                }
                _ => {
                    self.block::<PATH, 6>(x, n, y, m);
                    6
                }
            };
        }
    }
}

/// 3x3 convolution through `Linear`; the input is already padded.
pub(super) struct Conv3x3 {
    linear: Linear,
    c: usize,
    stride: (usize, usize), // (time, frequency)
}

impl Conv3x3 {
    pub fn read(r: &mut Reader, c: usize, m: usize, stride: (usize, usize)) -> Result<Self, Error> {
        let w = r.tensor(&[m, c, 3, 3])?;
        let b = r.tensor(&[m])?;
        Ok(Self { linear: Linear::new(9 * c, m, |i, o| w[(o * c + i % c) * 9 + i / c], b), c, stride })
    }

    /// `fi` = frequency width of the input; the output is `to` x `fo`.
    #[inline(always)]
    pub fn forward<const PATH: u8>(&self, x: &[f32], fi: usize, y: &mut [f32], to: usize, fo: usize) {
        const ROWS: usize = 6;
        let (c, m, n) = (self.c, self.linear.m, self.linear.n);
        let mut patch = [0.0f32; ROWS * 288];
        for i in (0..to * fo).step_by(ROWS) {
            let k = (to * fo - i).min(ROWS);
            for r in 0..k {
                let (t, f) = ((i + r) / fo * self.stride.0, (i + r) % fo * self.stride.1);
                for d in 0..3 {
                    let a = ((t + d) * fi + f) * c;
                    patch[r * n + d * 3 * c..][..3 * c].copy_from_slice(&x[a..a + 3 * c]);
                }
            }
            self.linear.forward::<PATH>(&patch, &mut y[i * m..], k);
        }
    }
}

/// Per-channel convolution: y[c] = b[c] + sum_k w[k][c] * x[position(k)][c]
pub(super) struct Depthwise {
    w: Vec<f32>,
    b: Vec<f32>,
}

impl Depthwise {
    pub fn read(r: &mut Reader, shape: &[usize]) -> Result<Self, Error> {
        let w = r.tensor(shape)?;
        let n = w.len() / D;
        Ok(Self { w: (0..n * D).map(|i| w[i % D * n + i / D]).collect(), b: r.tensor(&[D])? })
    }

    /// `taps` = pairs of (weight index, position in `x`).
    #[inline(always)]
    pub fn point<const PATH: u8>(&self, x: &[f32], taps: &[(usize, usize)], y: &mut [f32]) {
        for c in (0..D).step_by(PANEL) {
            let mut a = *panel(&self.b, c);
            for &(k, p) in taps {
                let (w, v) = (panel(&self.w, k * D + c), panel(x, p * D + c));
                for i in 0..PANEL {
                    a[i] = fma::<PATH>(w[i], v[i], a[i]);
                }
            }
            y[c..c + PANEL].copy_from_slice(&a);
        }
    }
}

/// `PANEL` values starting at `at`, as an array so that the compiler knows the length and vectorises the loop.
#[inline(always)]
fn panel(x: &[f32], at: usize) -> &[f32; PANEL] {
    x[at..].first_chunk().expect("panel out of bounds")
}

/// BiasNorm from Zipformer2.
pub(super) struct BiasNorm {
    bias: Vec<f32>,
    scale: f32,
}

impl BiasNorm {
    pub fn read(r: &mut Reader) -> Result<Self, Error> {
        Ok(Self { bias: r.tensor(&[D])?, scale: r.tensor(&[1])?[0] })
    }

    #[inline(always)]
    pub fn forward<const PATH: u8>(&self, x: &mut [f32]) {
        for row in x.chunks_exact_mut(D) {
            let mut a = [0.0f32; PANEL];
            for (v, b) in row.chunks_exact(PANEL).zip(self.bias.chunks_exact(PANEL)) {
                for i in 0..PANEL {
                    let d = v[i] - b[i];
                    a[i] = fma::<PATH>(d, d, a[i]);
                }
            }
            let s = self.scale / (a.iter().sum::<f32>() / D as f32).sqrt();
            for v in row {
                *v *= s;
            }
        }
    }
}

/// Shifts the memory left by `rows` rows and returns the space for the new rows.
#[inline(always)]
pub(super) fn shift(memory: &mut [f32], rows: usize, width: usize) -> &mut [f32] {
    memory.copy_within(rows * width.., 0);
    let keep = memory.len() - rows * width;
    &mut memory[keep..]
}
