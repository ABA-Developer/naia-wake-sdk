//! Matrix multiplication in panels of 16 columns. The only `unsafe` code in the SDK core is here and in its callers.
//!
//! Written with intrinsics because LLVM fails to vectorise it, and that makes the engine 4 times slower.

/// Number of outputs computed at once.
pub(super) const PANEL: usize = 16;

/// Code paths. One is chosen per step in `Engine::step` and passed on as the constant `PATH`.
///
/// No SIMD, runs anywhere.
pub(super) const SCALAR: u8 = 0;
/// 128-bit SIMD without FMA: SSE2 on x86-64, simd128 on WASM.
pub(super) const SIMD: u8 = 1;
/// SIMD with FMA: AVX2 on x86-64, NEON on aarch64.
pub(super) const FMA: u8 = 2;

/// The fastest path that every CPU of this target supports.
pub(super) const BASELINE: u8 = if cfg!(target_arch = "aarch64") {
    FMA
} else if cfg!(any(target_arch = "x86_64", all(target_arch = "wasm32", target_feature = "simd128"))) {
    SIMD
} else {
    SCALAR
};

/// `acc[m] = b + sum_i x[m * stride + i] * w[i * PANEL ..][..PANEL]`
///
/// # Safety
/// `x` must be valid for `(M - 1) * stride + n` elements, `w` for `n * PANEL`, and `b` for `PANEL`. The CPU that runs
/// this must support `PATH`.
#[inline(always)]
pub(super) unsafe fn accumulate<const PATH: u8, const M: usize>(
    n: usize,
    x: *const f32,
    stride: usize,
    w: *const f32,
    b: *const f32,
    acc: &mut [[f32; PANEL]; M],
) {
    // SAFETY: the pointer and CPU requirements are passed on from the caller.
    unsafe {
        match PATH {
            #[cfg(target_arch = "x86_64")]
            FMA => avx2::<M>(n, x, stride, w, b, acc),
            #[cfg(target_arch = "x86_64")]
            SIMD => sse2::<M>(n, x, stride, w, b, acc),
            #[cfg(target_arch = "aarch64")]
            FMA => neon::<M>(n, x, stride, w, b, acc),
            #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
            SIMD => simd128::<M>(n, x, stride, w, b, acc),
            _ => scalar::<M>(n, x, stride, w, b, acc),
        }
    }
}

// All kernels are `inline(never)`: there are dozens of call sites, and copying them there only makes the program
// bigger.

#[inline(never)]
unsafe fn scalar<const M: usize>(
    n: usize,
    x: *const f32,
    stride: usize,
    w: *const f32,
    b: *const f32,
    acc: &mut [[f32; PANEL]; M],
) {
    // SAFETY: see `accumulate`.
    unsafe {
        for row in acc.iter_mut() {
            *row = *b.cast();
        }
        for i in 0..n {
            let w: &[f32; PANEL] = &*w.add(i * PANEL).cast();
            for (m, row) in acc.iter_mut().enumerate() {
                let v = *x.add(m * stride + i);
                for (a, w) in row.iter_mut().zip(w) {
                    *a += v * w;
                }
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
#[inline(never)]
unsafe fn avx2<const M: usize>(
    n: usize,
    x: *const f32,
    stride: usize,
    w: *const f32,
    b: *const f32,
    acc: &mut [[f32; PANEL]; M],
) {
    use std::arch::x86_64::*;
    // SAFETY: see `accumulate`.
    unsafe {
        let mut a = [[_mm256_loadu_ps(b), _mm256_loadu_ps(b.add(8))]; M];
        for i in 0..n {
            let (w0, w1) = (_mm256_loadu_ps(w.add(i * PANEL)), _mm256_loadu_ps(w.add(i * PANEL + 8)));
            for (m, a) in a.iter_mut().enumerate() {
                let v = _mm256_broadcast_ss(&*x.add(m * stride + i));
                a[0] = _mm256_fmadd_ps(v, w0, a[0]);
                a[1] = _mm256_fmadd_ps(v, w1, a[1]);
            }
        }
        for m in 0..M {
            _mm256_storeu_ps(acc[m].as_mut_ptr(), a[m][0]);
            _mm256_storeu_ps(acc[m].as_mut_ptr().add(8), a[m][1]);
        }
    }
}

/// The panel of 16 is done as two halves of 8, so that 12 accumulators fit in the 16 xmm registers.
#[cfg(target_arch = "x86_64")]
#[inline(never)]
unsafe fn sse2<const M: usize>(
    n: usize,
    x: *const f32,
    stride: usize,
    w: *const f32,
    b: *const f32,
    acc: &mut [[f32; PANEL]; M],
) {
    use std::arch::x86_64::*;
    // SAFETY: see `accumulate`; SSE2 is always present on x86-64.
    unsafe {
        for h in [0, 8] {
            let mut a = [[_mm_loadu_ps(b.add(h)), _mm_loadu_ps(b.add(h + 4))]; M];
            for i in 0..n {
                let q = w.add(i * PANEL + h);
                let (w0, w1) = (_mm_loadu_ps(q), _mm_loadu_ps(q.add(4)));
                for (m, a) in a.iter_mut().enumerate() {
                    let v = _mm_set1_ps(*x.add(m * stride + i));
                    a[0] = _mm_add_ps(a[0], _mm_mul_ps(w0, v));
                    a[1] = _mm_add_ps(a[1], _mm_mul_ps(w1, v));
                }
            }
            for m in 0..M {
                _mm_storeu_ps(acc[m].as_mut_ptr().add(h), a[m][0]);
                _mm_storeu_ps(acc[m].as_mut_ptr().add(h + 4), a[m][1]);
            }
        }
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
#[inline(never)]
unsafe fn neon<const M: usize>(
    n: usize,
    x: *const f32,
    stride: usize,
    w: *const f32,
    b: *const f32,
    acc: &mut [[f32; PANEL]; M],
) {
    use std::arch::aarch64::*;
    // SAFETY: see `accumulate`.
    unsafe {
        let mut a = [[vld1q_f32(b), vld1q_f32(b.add(4)), vld1q_f32(b.add(8)), vld1q_f32(b.add(12))]; M];
        for i in 0..n {
            let q = w.add(i * PANEL);
            let row = [vld1q_f32(q), vld1q_f32(q.add(4)), vld1q_f32(q.add(8)), vld1q_f32(q.add(12))];
            for (m, a) in a.iter_mut().enumerate() {
                let v = *x.add(m * stride + i);
                for k in 0..4 {
                    a[k] = vfmaq_n_f32(a[k], row[k], v);
                }
            }
        }
        for (acc, a) in acc.iter_mut().zip(&a) {
            for (k, v) in a.iter().enumerate() {
                vst1q_f32(acc.as_mut_ptr().add(4 * k), *v);
            }
        }
    }
}

/// The panel of 16 is done as two halves of 8, so that 12 accumulators fit in the 16 xmm registers of x86.
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
#[inline(never)]
unsafe fn simd128<const M: usize>(
    n: usize,
    x: *const f32,
    stride: usize,
    w: *const f32,
    b: *const f32,
    acc: &mut [[f32; PANEL]; M],
) {
    use std::arch::wasm32::*;
    // SAFETY: see `accumulate`.
    unsafe {
        for h in [0, 8] {
            let mut a = [[v128_load(b.add(h).cast()), v128_load(b.add(h + 4).cast())]; M];
            for i in 0..n {
                let q = w.add(i * PANEL + h);
                let (w0, w1) = (v128_load(q.cast()), v128_load(q.add(4).cast()));
                for (m, a) in a.iter_mut().enumerate() {
                    let v = v128_load32_splat(x.add(m * stride + i).cast());
                    a[0] = f32x4_add(a[0], f32x4_mul(w0, v));
                    a[1] = f32x4_add(a[1], f32x4_mul(w1, v));
                }
            }
            for m in 0..M {
                v128_store(acc[m].as_mut_ptr().add(h).cast(), a[m][0]);
                v128_store(acc[m].as_mut_ptr().add(h + 4).cast(), a[m][1]);
            }
        }
    }
}
