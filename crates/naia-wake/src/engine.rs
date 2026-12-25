//! Inference engine made for the NAIA listener and heads. The weights (`Engine`) are shared, the memory (`State`)
//! belongs to one stream.
//!
//! It only understands this architecture. ONNX Runtime is the reference; see `matches_onnx_runtime` in the tests.
mod head;
mod kernel;
mod layers;
mod listener;
mod math;

use head::{Head, HeadState};
use kernel::BASELINE;
#[cfg(target_arch = "x86_64")]
use kernel::FMA;
use listener::{Listener, ListenerState};

use crate::model::Reader;
use crate::Error;

pub(crate) use crate::fbank::MEL;
pub(crate) use head::CONTEXT;

/// Fbank frames read per step.
pub(crate) const WINDOW: usize = 45;
/// Fbank frames to move forward per step (320 ms).
pub(crate) const HOP: usize = 32;
/// Scores produced per step.
pub(crate) const OUT: usize = 8;

const D: usize = 128; // listener channels
const DIM: usize = 320; // listener output per frame
const HEADS: usize = 3; // final score = mean of three heads

pub(crate) struct Engine {
    listener: Listener,
    heads: Vec<Head>,
}

pub(crate) struct State {
    listener: ListenerState,
    heads: Vec<HeadState>,
}

/// Temporary space for one step; its contents mean nothing outside that step.
pub(crate) struct Scratch {
    a: Vec<f32>,
    b: Vec<f32>,
    e: Vec<f32>,
    z: Vec<f32>,
    orig: Vec<f32>,
    work: Work,
}

struct Work {
    a: Vec<f32>,
    b: Vec<f32>,
    attn: Vec<f32>,
}

impl Scratch {
    pub fn new() -> Self {
        let zeros = |n: usize| vec![0.0; n];
        Self {
            a: zeros(22 * 19 * D),
            b: zeros(21 * 39 * 32),
            e: zeros(16 * 19 * D),
            z: zeros(16 * D),
            orig: zeros(16 * D),
            work: Work { a: zeros(16 * 544), b: zeros(16 * 544), attn: zeros(4 * 16 * 80) },
        }
    }
}

impl Engine {
    pub fn read(r: &mut Reader) -> Result<Self, Error> {
        Ok(Self { listener: Listener::read(r)?, heads: (0..HEADS).map(|_| Head::read(r)).collect::<Result<_, _>>()? })
    }

    pub fn state(&self) -> State {
        State { listener: self.listener.state(), heads: self.heads.iter().map(Head::state).collect() }
    }

    /// `WINDOW` fbank frames -> `OUT` logits.
    pub fn step(&self, state: &mut State, scratch: &mut Scratch, features: &[f32]) -> [f32; OUT] {
        #[cfg(target_arch = "x86_64")]
        if has_avx2() {
            // SAFETY: both CPU features were just checked.
            return unsafe { self.step_avx2(state, scratch, features) };
        }
        self.run::<BASELINE>(state, scratch, features)
    }

    /// Every code path this CPU can run, so that the tests can compare them.
    #[cfg(test)]
    pub fn paths() -> Vec<(&'static str, Step)> {
        let mut paths: Vec<(&'static str, Step)> =
            vec![("scalar", Self::run::<{ kernel::SCALAR }>), ("target baseline", Self::run::<BASELINE>)];
        #[cfg(target_arch = "x86_64")]
        if has_avx2() {
            // SAFETY: both CPU features were just checked.
            paths.push(("AVX2", |engine, state, scratch, x| unsafe { engine.step_avx2(state, scratch, x) }));
        }
        paths
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2,fma")]
    unsafe fn step_avx2(&self, state: &mut State, scratch: &mut Scratch, features: &[f32]) -> [f32; OUT] {
        self.run::<FMA>(state, scratch, features)
    }

    #[inline(always)]
    fn run<const PATH: u8>(&self, state: &mut State, scratch: &mut Scratch, features: &[f32]) -> [f32; OUT] {
        let frames = self.listener.forward::<PATH>(&mut state.listener, features, scratch);
        let mut scores = [0.0f32; OUT];
        for (score, e) in scores.iter_mut().zip(frames.chunks_exact(DIM)) {
            for (head, memory) in self.heads.iter().zip(&mut state.heads) {
                *score += head.forward::<PATH>(memory, e) / HEADS as f32;
            }
        }
        scores
    }
}

#[cfg(test)]
pub(crate) type Step = fn(&Engine, &mut State, &mut Scratch, &[f32]) -> [f32; OUT];

#[cfg(target_arch = "x86_64")]
fn has_avx2() -> bool {
    std::arch::is_x86_feature_detected!("avx2") && std::arch::is_x86_feature_detected!("fma")
}
