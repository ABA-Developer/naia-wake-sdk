//! Element-wise functions in a shape the compiler can vectorise. `PATH` = code path, see `kernel`.
use std::f32::consts::{LN_2, LOG2_E};

use super::kernel::FMA;

#[inline(always)]
pub(super) fn fma<const PATH: u8>(a: f32, b: f32, c: f32) -> f32 {
    if PATH == FMA {
        a.mul_add(b, c)
    } else {
        a * b + c
    }
}

#[inline(always)]
pub(super) fn exp<const PATH: u8>(x: f32) -> f32 {
    let x = x.clamp(-87.0, 88.0);
    let t = x * LOG2_E + 12_582_912.0; // rounding through the mantissa
    let n = t - 12_582_912.0;
    let r = fma::<PATH>(n, 2.121_944_4e-4, fma::<PATH>(n, -0.693_359_4, x));
    let p = fma::<PATH>(1.987_569_1e-4, r, 1.398_2e-3);
    let p = fma::<PATH>(p, r, 8.333_452e-3);
    let p = fma::<PATH>(p, r, 4.166_579_6e-2);
    let p = fma::<PATH>(p, r, 1.666_666_5e-1);
    let p = fma::<PATH>(p, r, 0.5);
    let y = fma::<PATH>(p, r * r, r) + 1.0;
    y * f32::from_bits((t.to_bits() << 23).wrapping_add(0x3f80_0000))
}

/// ln(1 + e) for e in [0, 1].
#[inline(always)]
fn ln_1p<const PATH: u8>(e: f32) -> f32 {
    let big = e > 0.414_213_56;
    let r = if big { 0.5 * e - 0.5 } else { e };
    let k = if big { LN_2 } else { 0.0 };
    let y = fma::<PATH>(7.037_683_6e-2, r, -1.151_461e-1);
    let y = fma::<PATH>(y, r, 1.167_699_9e-1);
    let y = fma::<PATH>(y, r, -1.242_014_1e-1);
    let y = fma::<PATH>(y, r, 1.424_932_3e-1);
    let y = fma::<PATH>(y, r, -1.666_805_8e-1);
    let y = fma::<PATH>(y, r, 2.000_071_5e-1);
    let y = fma::<PATH>(y, r, -2.499_999_4e-1);
    let y = fma::<PATH>(y, r, 3.333_333e-1);
    let z = r * r;
    y * r * z - 0.5 * z + r + k
}

/// ln(1 + e^(x - shift)) - 0.08 x - offset
#[inline(always)]
fn swoosh<const PATH: u8>(x: &mut [f32], shift: f32, offset: f32) {
    for v in x {
        let z = *v - shift;
        *v = z.max(0.0) + ln_1p::<PATH>(exp::<PATH>(-z.abs())) - 0.08 * *v - offset;
    }
}

#[inline(always)]
pub(super) fn swoosh_l<const PATH: u8>(x: &mut [f32]) {
    swoosh::<PATH>(x, 4.0, 0.035);
}

#[inline(always)]
pub(super) fn swoosh_r<const PATH: u8>(x: &mut [f32]) {
    swoosh::<PATH>(x, 1.0, 0.313_261_7);
}

#[inline(always)]
pub(super) fn sigmoid<const PATH: u8>(x: f32) -> f32 {
    1.0 / (1.0 + exp::<PATH>(-x))
}

#[inline(always)]
pub(super) fn tanh<const PATH: u8>(x: f32) -> f32 {
    1.0 - 2.0 / (1.0 + exp::<PATH>(2.0 * x))
}

#[inline(always)]
pub(super) fn add(y: &mut [f32], x: &[f32]) {
    for (a, b) in y.iter_mut().zip(x) {
        *a += b;
    }
}
