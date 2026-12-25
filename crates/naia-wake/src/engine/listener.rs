//! Listener: the streaming Zipformer2 encoder from k2-fsa (chunk 16, left context 64), used as is.
use std::array::from_fn;

use super::layers::{shift, BiasNorm, Conv3x3, Depthwise, Linear};
use super::math::{add, exp, fma, sigmoid, swoosh_l, swoosh_r, tanh};
use super::{Scratch, Work, D, DIM, MEL, OUT};
use crate::model::Reader;
use crate::Error;

const CHUNK: usize = 16; // frames per step at full rate
const LEFT: usize = 64; // left context at full rate
/// (rate reduction, number of attention heads)
const STACKS: [(usize, usize); 6] = [(1, 4), (2, 4), (4, 4), (8, 8), (4, 4), (2, 4)];
const BINS: usize = 19; // frequencies left after the front convolutions
const ROW: usize = BINS * D;
const WIDE: usize = 384;
const KEY: usize = 32;
const POS: usize = 4;
const VALUE: usize = 12;
const NONLIN: usize = 96;
const CAUSAL: usize = 8; // length of the causal convolution

struct FeedForward {
    up: Linear,
    down: Linear,
}

struct Attention {
    input: Linear,
    output: Linear,
}

struct ConvModule {
    input: Linear,
    causal: Depthwise,
    chunk: Depthwise,
    chunk_scale: Vec<f32>,
    output: Linear,
}

/// One stack = one Zipformer2 layer at 1/`rate` of the full rate.
struct Stack {
    rate: usize,
    heads: usize,
    frames: usize, // new frames per step
    left: usize,   // old frames remembered
    down: Vec<f32>,
    up_mix: Vec<f32>,
    query_key_pos: Linear,
    pos: Vec<f32>,
    ff1: FeedForward,
    nonlin_in: Linear,
    nonlin_out: Linear,
    attn1: Attention,
    conv1: ConvModule,
    ff2: FeedForward,
    mid_scale: Vec<f32>,
    attn2: Attention,
    conv2: ConvModule,
    ff3: FeedForward,
    norm: BiasNorm,
    bypass: Vec<f32>,
}

struct StackState {
    keys: Vec<f32>,
    nonlin: Vec<f32>,
    values: [Vec<f32>; 2],
    conv: [Vec<f32>; 2],
}

pub(super) struct Listener {
    conv: [Conv3x3; 3],
    depthwise: Depthwise,
    widen: Linear,
    narrow: Linear,
    embed: Linear,
    norm: BiasNorm,
    stacks: Vec<Stack>,
    down: Vec<f32>,
    project: Linear,
}

pub(super) struct ListenerState {
    front: Vec<f32>,
    stacks: Vec<StackState>,
    seen: usize, // full-rate frames processed so far, stops at LEFT
}

impl FeedForward {
    fn read(r: &mut Reader, m: usize) -> Result<Self, Error> {
        Ok(Self { up: Linear::read(r, D, m)?, down: Linear::read(r, m, D)? })
    }

    #[inline(always)]
    fn add<const PATH: u8>(&self, x: &mut [f32], s: usize, w: &mut Work) {
        let a = &mut w.a[..s * self.up.m];
        self.up.forward::<PATH>(x, a, s);
        swoosh_l::<PATH>(a);
        self.down.forward::<PATH>(a, &mut w.b, s);
        add(x, &w.b[..s * D]);
    }
}

impl Attention {
    fn read(r: &mut Reader, heads: usize) -> Result<Self, Error> {
        Ok(Self { input: Linear::read(r, D, heads * VALUE)?, output: Linear::read(r, heads * VALUE, D)? })
    }

    #[inline(always)]
    fn add<const PATH: u8>(&self, values: &mut [f32], x: &mut [f32], heads: usize, s: usize, n: usize, w: &mut Work) {
        let width = heads * VALUE;
        self.input.forward::<PATH>(x, shift(values, s, width), s);
        let out = &mut w.a[..s * width];
        for h in 0..heads {
            for t in 0..s {
                let mut z = [0.0f32; VALUE];
                for (p, v) in w.attn[(h * s + t) * n..][..n].iter().zip(values.chunks_exact(width)) {
                    let v = &v[h * VALUE..][..VALUE];
                    for i in 0..VALUE {
                        z[i] = fma::<PATH>(*p, v[i], z[i]);
                    }
                }
                out[t * width + h * VALUE..][..VALUE].copy_from_slice(&z);
            }
        }
        self.output.forward::<PATH>(out, &mut w.b, s);
        add(x, &w.b[..s * D]);
    }
}

impl ConvModule {
    fn read(r: &mut Reader, s: usize) -> Result<Self, Error> {
        let input = Linear::read(r, D, 2 * D)?;
        let causal = Depthwise::read(r, &[D, 1, CAUSAL])?;
        let chunk = Depthwise::read(r, &[D, 1, 15])?;
        let scale = r.tensor(&[D, s])?;
        let chunk_scale = (0..s * D).map(|i| scale[i % D * s + i / D]).collect();
        Ok(Self { input, causal, chunk, chunk_scale, output: Linear::read(r, D, D)? })
    }

    #[inline(always)]
    fn add<const PATH: u8>(&self, memory: &mut [f32], x: &mut [f32], s: usize, w: &mut Work) {
        self.input.forward::<PATH>(x, &mut w.a, s);
        for (y, r) in shift(memory, s, D).chunks_exact_mut(D).zip(w.a.chunks_exact(2 * D)) {
            for i in 0..D {
                y[i] = r[i] * sigmoid::<PATH>(r[D + i]);
            }
        }
        let now = &memory[(CAUSAL - 1) * D..];
        let mut y = [0.0f32; D];
        for t in 0..s {
            let out = &mut w.a[t * D..][..D];
            self.causal.point::<PATH>(memory, &from_fn::<_, CAUSAL, _>(|k| (k, t + k)), out);
            // 15-tap convolution that only sees frames inside this chunk.
            let (from, to) = (7usize.saturating_sub(t), 15.min(s + 7 - t));
            let taps: [_; 15] = from_fn(|k| (k, (t + k).saturating_sub(7)));
            self.chunk.point::<PATH>(now, &taps[from..to], &mut y);
            for i in 0..D {
                out[i] = fma::<PATH>(y[i], self.chunk_scale[t * D + i], out[i]);
            }
        }
        let a = &mut w.a[..s * D];
        swoosh_r::<PATH>(a);
        self.output.forward::<PATH>(a, &mut w.b, s);
        add(x, &w.b[..s * D]);
    }
}

impl Stack {
    fn read(r: &mut Reader, rate: usize, heads: usize) -> Result<Self, Error> {
        let (frames, left) = (CHUNK / rate, LEFT / rate);
        Ok(Self {
            rate,
            heads,
            frames,
            left,
            down: if rate > 1 { r.tensor(&[rate])? } else { Vec::new() },
            query_key_pos: Linear::read(r, D, heads * (2 * KEY + POS))?,
            pos: r.tensor(&[heads, POS, 2 * frames - 1 + left])?,
            ff1: FeedForward::read(r, 144)?,
            nonlin_in: Linear::read(r, D, 3 * NONLIN)?,
            nonlin_out: Linear::read(r, NONLIN, D)?,
            attn1: Attention::read(r, heads)?,
            conv1: ConvModule::read(r, frames)?,
            ff2: FeedForward::read(r, 192)?,
            mid_scale: r.tensor(&[D])?,
            attn2: Attention::read(r, heads)?,
            conv2: ConvModule::read(r, frames)?,
            ff3: FeedForward::read(r, 240)?,
            norm: BiasNorm::read(r)?,
            bypass: r.tensor(&[D])?,
            up_mix: if rate > 1 { r.tensor(&[D])? } else { Vec::new() },
        })
    }

    fn state(&self) -> StackState {
        let n = self.left + self.frames;
        let zeros = |len: usize| vec![0.0; len];
        StackState {
            keys: zeros(n * self.heads * KEY),
            nonlin: zeros(n * NONLIN),
            values: [zeros(n * self.heads * VALUE), zeros(n * self.heads * VALUE)],
            conv: [zeros((CAUSAL - 1 + self.frames) * D), zeros((CAUSAL - 1 + self.frames) * D)],
        }
    }

    /// `x` = `[frames][D]` at the rate of this stack.
    #[inline(always)]
    fn forward<const PATH: u8>(&self, m: &mut StackState, x: &mut [f32], seen: usize, w: &mut Work, orig: &mut [f32]) {
        let (heads, s) = (self.heads, self.frames);
        let n = self.left + s;
        let orig = &mut orig[..s * D];
        orig.copy_from_slice(x);
        self.attention_weights::<PATH>(&mut m.keys, x, seen, w);
        self.ff1.add::<PATH>(x, s, w);
        self.nonlin_attention::<PATH>(&mut m.nonlin, x, w);
        self.attn1.add::<PATH>(&mut m.values[0], x, heads, s, n, w);
        self.conv1.add::<PATH>(&mut m.conv[0], x, s, w);
        self.ff2.add::<PATH>(x, s, w);
        blend(orig, x, &self.mid_scale);
        self.attn2.add::<PATH>(&mut m.values[1], x, heads, s, n, w);
        self.conv2.add::<PATH>(&mut m.conv[1], x, s, w);
        self.ff3.add::<PATH>(x, s, w);
        self.norm.forward::<PATH>(x);
        blend(orig, x, &self.bypass);
    }

    /// Attention weights `[heads][frames][left + frames]` into `w.attn`, shared by the next three modules.
    #[inline(always)]
    fn attention_weights<const PATH: u8>(&self, keys: &mut [f32], x: &[f32], seen: usize, w: &mut Work) {
        let (heads, s, left) = (self.heads, self.frames, self.left);
        let n = left + s;
        let width = heads * KEY;
        let cols = self.query_key_pos.m;
        self.query_key_pos.forward::<PATH>(x, &mut w.a, s);
        for (k, r) in shift(keys, s, width).chunks_exact_mut(width).zip(w.a.chunks_exact(cols)) {
            k.copy_from_slice(&r[width..2 * width]);
        }
        let offsets = 2 * s - 1 + left;
        for h in 0..heads {
            for t in 0..s {
                let r = &w.a[t * cols..][..cols];
                let (query, p) = (&r[h * KEY..][..KEY], &r[2 * width + h * POS..][..POS]);
                let row = &mut w.attn[(h * s + t) * n..][..n];
                for (score, k) in row.iter_mut().zip(keys.chunks_exact(width)) {
                    *score = dot::<PATH>(query, &k[h * KEY..][..KEY]);
                }
                for (d, p) in p.iter().enumerate() {
                    let e = &self.pos[(h * POS + d) * offsets + s - 1 - t..][..n];
                    for (score, e) in row.iter_mut().zip(e) {
                        *score = fma::<PATH>(*p, *e, *score);
                    }
                }
                // Memory that is not filled yet at the start of a session must not be visible.
                for (j, score) in row[..left].iter_mut().enumerate() {
                    if seen < LEFT - j * self.rate {
                        *score = -1000.0;
                    }
                }
                softmax::<PATH>(row);
            }
        }
    }

    /// Nonlinear attention, uses only the first attention head.
    #[inline(always)]
    fn nonlin_attention<const PATH: u8>(&self, memory: &mut [f32], x: &mut [f32], w: &mut Work) {
        let s = self.frames;
        let n = self.left + s;
        self.nonlin_in.forward::<PATH>(x, &mut w.a, s);
        for (y, r) in shift(memory, s, NONLIN).chunks_exact_mut(NONLIN).zip(w.a.chunks_exact(3 * NONLIN)) {
            for i in 0..NONLIN {
                y[i] = r[NONLIN + i] * tanh::<PATH>(r[i]);
            }
        }
        for t in 0..s {
            let mut z = [0.0f32; NONLIN];
            for (p, v) in w.attn[t * n..][..n].iter().zip(memory.chunks_exact(NONLIN)) {
                for i in 0..NONLIN {
                    z[i] = fma::<PATH>(*p, v[i], z[i]);
                }
            }
            let gate = &w.a[(3 * t + 2) * NONLIN..][..NONLIN];
            for i in 0..NONLIN {
                w.b[t * NONLIN + i] = z[i] * gate[i];
            }
        }
        self.nonlin_out.forward::<PATH>(&w.b[..s * NONLIN], &mut w.a, s);
        add(x, &w.a[..s * D]);
    }
}

impl Listener {
    pub fn read(r: &mut Reader) -> Result<Self, Error> {
        let conv =
            [Conv3x3::read(r, 1, 8, (1, 1))?, Conv3x3::read(r, 8, 32, (2, 2))?, Conv3x3::read(r, 32, D, (1, 2))?];
        let depthwise = Depthwise::read(r, &[D, 1, 7, 7])?;
        let w = r.tensor(&[WIDE, D, 1, 1])?;
        let widen = Linear::new(D, WIDE, |i, o| w[o * D + i], r.tensor(&[WIDE])?);
        let w = r.tensor(&[D, WIDE, 1, 1])?;
        let narrow = Linear::new(WIDE, D, |i, o| w[o * WIDE + i], r.tensor(&[D])?);
        // Stored as [channel][frequency]; here it is [frequency][channel].
        let w = r.tensor(&[ROW, D])?;
        let embed = Linear::new(ROW, D, |i, o| w[(i % D * BINS + i / D) * D + o], r.tensor(&[D])?);
        let norm = BiasNorm::read(r)?;
        let stacks = STACKS.iter().map(|(rate, heads)| Stack::read(r, *rate, *heads)).collect::<Result<_, _>>()?;
        let down = r.tensor(&[2])?;
        Ok(Self { conv, depthwise, widen, narrow, embed, norm, stacks, down, project: Linear::read(r, D, DIM)? })
    }

    pub fn state(&self) -> ListenerState {
        ListenerState { front: vec![0.0; 3 * ROW], stacks: self.stacks.iter().map(Stack::state).collect(), seen: 0 }
    }

    /// 45 fbank frames -> 8 frames of 320 values.
    #[inline(always)]
    pub fn forward<const PATH: u8>(
        &self,
        m: &mut ListenerState,
        features: &[f32],
        k: &mut Scratch,
    ) -> [f32; OUT * DIM] {
        self.front::<PATH>(&mut m.front, features, k);
        let z = &mut k.z;
        self.embed.forward::<PATH>(&k.e, z, CHUNK);
        self.norm.forward::<PATH>(z);
        let y = &mut k.b[..CHUNK * D];
        for (stack, memory) in self.stacks.iter().zip(&mut m.stacks) {
            if stack.rate == 1 {
                stack.forward::<PATH>(memory, z, m.seen, &mut k.work, &mut k.orig);
                continue;
            }
            let low = &mut y[..stack.frames * D];
            downsample(z, &stack.down, low);
            stack.forward::<PATH>(memory, low, m.seen, &mut k.work, &mut k.orig);
            for (t, r) in z.chunks_exact_mut(D).enumerate() {
                let v = &low[t / stack.rate * D..][..D];
                for i in 0..D {
                    r[i] += (v[i] - r[i]) * stack.up_mix[i];
                }
            }
        }
        m.seen = (m.seen + CHUNK).min(LEFT);
        downsample(z, &self.down, &mut y[..OUT * D]);
        let mut out = [0.0f32; OUT * DIM];
        self.project.forward::<PATH>(y, &mut out, OUT);
        out
    }

    /// Three 3x3 convolutions, then one ConvNeXt block; the result is `[CHUNK][BINS][D]` in `k.e`.
    #[inline(always)]
    fn front<const PATH: u8>(&self, memory: &mut [f32], features: &[f32], k: &mut Scratch) {
        let (a, b, e) = (&mut k.a, &mut k.b, &mut k.e);
        // Zero padding on both sides of the frequency axis: 45 x 82.
        for (y, r) in b.chunks_exact_mut(MEL + 2).zip(features.chunks_exact(MEL)) {
            y[0] = 0.0;
            y[MEL + 1] = 0.0;
            y[1..=MEL].copy_from_slice(r);
        }
        self.conv[0].forward::<PATH>(b, 82, a, 43, 80);
        swoosh_r::<PATH>(&mut a[..43 * 80 * 8]);
        self.conv[1].forward::<PATH>(a, 80, b, 21, 39);
        swoosh_r::<PATH>(&mut b[..21 * 39 * 32]);
        a[..3 * ROW].copy_from_slice(memory);
        self.conv[2].forward::<PATH>(b, 39, &mut a[3 * ROW..], BINS, BINS);
        swoosh_r::<PATH>(&mut a[3 * ROW..22 * ROW]);
        memory.copy_from_slice(&a[CHUNK * ROW..(CHUNK + 3) * ROW]);
        e.copy_from_slice(&a[3 * ROW..(CHUNK + 3) * ROW]);
        // Six points at a time, to stay in cache.
        const ROWS: usize = 6;
        let (mut dw, mut wide, mut out) = ([0.0f32; ROWS * D], [0.0f32; ROWS * WIDE], [0.0f32; ROWS * D]);
        for i in (0..CHUNK * BINS).step_by(ROWS) {
            let rows = (CHUNK * BINS - i).min(ROWS);
            for r in 0..rows {
                let (t, f) = ((i + r) / BINS, (i + r) % BINS);
                let (f0, f1) = (3usize.saturating_sub(f), 7.min(BINS + 3 - f));
                // Build an array first: nested iterators in the innermost loop are not inlined and take 10% of the
                // time.
                let (mut taps, mut n) = ([(0, 0); 49], 0);
                for dt in 0..7 {
                    for df in f0..f1 {
                        taps[n] = (dt * 7 + df, (t + dt) * BINS + f + df - 3);
                        n += 1;
                    }
                }
                self.depthwise.point::<PATH>(a, &taps[..n], &mut dw[r * D..][..D]);
            }
            self.widen.forward::<PATH>(&dw, &mut wide, rows);
            swoosh_l::<PATH>(&mut wide[..rows * WIDE]);
            self.narrow.forward::<PATH>(&wide, &mut out, rows);
            add(&mut e[i * D..][..rows * D], &out[..rows * D]);
        }
    }
}

/// x = orig + (x - orig) * scale
#[inline(always)]
fn blend(orig: &[f32], x: &mut [f32], scale: &[f32]) {
    for (r, o) in x.chunks_exact_mut(D).zip(orig.chunks_exact(D)) {
        for i in 0..D {
            r[i] = o[i] + (r[i] - o[i]) * scale[i];
        }
    }
}

/// Weighted mean of every `w.len()` frames.
#[inline(always)]
fn downsample(x: &[f32], w: &[f32], y: &mut [f32]) {
    for (r, group) in y.chunks_exact_mut(D).zip(x.chunks_exact(w.len() * D)) {
        r.fill(0.0);
        for (v, w) in group.chunks_exact(D).zip(w) {
            for i in 0..D {
                r[i] += v[i] * w;
            }
        }
    }
}

#[inline(always)]
fn dot<const PATH: u8>(a: &[f32], b: &[f32]) -> f32 {
    const LANES: usize = 16;
    let mut acc = [0.0f32; LANES];
    for (a, b) in a.chunks_exact(LANES).zip(b.chunks_exact(LANES)) {
        for i in 0..LANES {
            acc[i] = fma::<PATH>(a[i], b[i], acc[i]);
        }
    }
    acc.iter().sum()
}

#[inline(always)]
fn softmax<const PATH: u8>(row: &mut [f32]) {
    let max = row.iter().copied().fold(f32::MIN, f32::max);
    for v in row.iter_mut() {
        *v = exp::<PATH>(*v - max);
    }
    let z = 1.0 / row.iter().sum::<f32>();
    for v in row.iter_mut() {
        *v *= z;
    }
}
