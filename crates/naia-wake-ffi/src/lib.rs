//! C ABI on top of `naia-wake`. The contract is in `include/naia_wake.h`; change both together.
#![deny(unsafe_op_in_unsafe_fn)]

use std::alloc::{alloc, dealloc, Layout};
use std::collections::VecDeque;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr;
use std::slice;
use std::time::Duration;

use naia_wake::{Config, Detection, Detector, Error, Model, Sensitivity};

const ABI_VERSION: u32 = 1;

const ERR_ARGUMENT: i32 = -1;
const ERR_SAMPLE_RATE: i32 = -2;
const ERR_SAMPLES_OUT_OF_RANGE: i32 = -3;
const ERR_INVALID_MODEL: i32 = -4;
const ERR_MODEL_VERSION: i32 = -5;
const ERR_INTERNAL: i32 = -99;

const ALIGN: usize = 16;

pub struct NaiaModel(Model);

pub struct NaiaDetector {
    detector: Detector,
    pending: VecDeque<Detection>,
}

#[repr(C)]
pub struct NaiaDetection {
    pub at_ms: u64,
    pub score: f32,
}

fn code(e: &Error) -> i32 {
    match e {
        Error::InvalidModel(_) => ERR_INVALID_MODEL,
        Error::UnsupportedModelVersion(_) => ERR_MODEL_VERSION,
        Error::UnsupportedSampleRate(_) => ERR_SAMPLE_RATE,
        Error::SamplesOutOfRange => ERR_SAMPLES_OUT_OF_RANGE,
        _ => ERR_INTERNAL,
    }
}

// The Rust standard library calls fstat only to print a panic backtrace. Apple requires a privacy manifest in every
// framework that imports it, and Flutter cannot ship one yet, so on iOS the function is replaced with one that always
// fails.
#[cfg(all(target_os = "ios", target_arch = "aarch64"))]
std::arch::global_asm!(".private_extern _fstat", ".globl _fstat", ".p2align 2", "_fstat:", "mov w0, #-1", "ret",);

/// A panic must not cross into another language.
fn guard<T>(fallback: T, f: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(fallback)
}

/// # Safety
/// `p` must point to `n` initialised elements of `T`, or `n` = 0.
unsafe fn input<'a, T>(p: *const T, n: usize) -> Option<&'a [T]> {
    if n == 0 {
        return Some(&[]);
    }
    if p.is_null() || !p.is_aligned() || n > isize::MAX as usize / size_of::<T>() {
        return None;
    }
    // SAFETY: guaranteed by the caller, and null, alignment, and size are already checked.
    Some(unsafe { slice::from_raw_parts(p, n) })
}

#[no_mangle]
pub extern "C" fn naia_abi_version() -> u32 {
    ABI_VERSION
}

/// Memory for sending audio or a model, used by WASM hosts. Return it with `naia_dealloc`.
#[no_mangle]
pub extern "C" fn naia_alloc(len: usize) -> *mut u8 {
    match Layout::from_size_align(len.max(1), ALIGN) {
        // SAFETY: the size is not zero.
        Ok(layout) => unsafe { alloc(layout) },
        Err(_) => ptr::null_mut(),
    }
}

/// # Safety
/// `p` must come from `naia_alloc` with the same `len` and must not have been returned yet.
#[no_mangle]
pub unsafe extern "C" fn naia_dealloc(p: *mut u8, len: usize) {
    if let (false, Ok(layout)) = (p.is_null(), Layout::from_size_align(len.max(1), ALIGN)) {
        // SAFETY: guaranteed by the caller.
        unsafe { dealloc(p, layout) };
    }
}

/// # Safety
/// `bytes` must point to `len` bytes; `error` may be NULL or point to one `int32_t`.
#[no_mangle]
pub unsafe extern "C" fn naia_model_new(bytes: *const u8, len: usize, error: *mut i32) -> *mut NaiaModel {
    let result = guard(Err(ERR_INTERNAL), || {
        // SAFETY: guaranteed by the caller.
        let bytes = unsafe { input(bytes, len) }.ok_or(ERR_ARGUMENT)?;
        Model::from_bytes(bytes).map_err(|e| code(&e))
    });
    let (model, status) = match result {
        Ok(m) => (Box::into_raw(Box::new(NaiaModel(m))), 0),
        Err(e) => (ptr::null_mut(), e),
    };
    if !error.is_null() {
        // SAFETY: guaranteed by the caller.
        unsafe { error.write(status) };
    }
    model
}

/// Detectors that are still alive stay usable after their model is freed.
///
/// # Safety
/// `model` must be NULL, or come from `naia_model_new` and not be freed yet.
#[no_mangle]
pub unsafe extern "C" fn naia_model_free(model: *mut NaiaModel) {
    if !model.is_null() {
        // SAFETY: guaranteed by the caller.
        drop(unsafe { Box::from_raw(model) });
    }
}

/// `sensitivity`: 0 normal, 1 high, 2 uses `threshold` (0 to 1). NULL if an argument is wrong.
///
/// # Safety
/// `model` must be NULL, or come from `naia_model_new` and not be freed yet.
#[no_mangle]
pub unsafe extern "C" fn naia_detector_new(
    model: *const NaiaModel,
    sensitivity: i32,
    threshold: f32,
    cooldown_ms: u32,
) -> *mut NaiaDetector {
    // SAFETY: guaranteed by the caller.
    let Some(model) = (unsafe { model.as_ref() }) else { return ptr::null_mut() };
    let sensitivity = match sensitivity {
        0 => Sensitivity::Normal,
        1 => Sensitivity::High,
        2 if (0.0..=1.0).contains(&threshold) => Sensitivity::Threshold(threshold),
        _ => return ptr::null_mut(),
    };
    let config =
        Config::default().with_sensitivity(sensitivity).with_cooldown(Duration::from_millis(cooldown_ms.into()));
    guard(ptr::null_mut(), || {
        Box::into_raw(Box::new(NaiaDetector { detector: Detector::new(&model.0, config), pending: VecDeque::new() }))
    })
}

fn push(d: &mut NaiaDetector, f: impl FnOnce(&mut Detector) -> Result<Vec<Detection>, Error>) -> i32 {
    match guard(None, || Some(f(&mut d.detector))) {
        Some(Ok(hits)) => {
            d.pending.extend(hits);
            d.pending.len().try_into().unwrap_or(i32::MAX)
        }
        Some(Err(e)) => code(&e),
        None => {
            // A computation that stopped halfway leaves its memory half finished.
            guard((), || d.detector.reset());
            ERR_INTERNAL
        }
    }
}

/// Returns the number of detections waiting for `naia_detector_next`, or a negative error code.
///
/// # Safety
/// `d` must come from `naia_detector_new` and must not be in use by another thread; `samples` points to `n` values.
#[no_mangle]
pub unsafe extern "C" fn naia_detector_push_f32(
    d: *mut NaiaDetector,
    samples: *const f32,
    n: usize,
    sample_rate: u32,
) -> i32 {
    // SAFETY: guaranteed by the caller.
    let (Some(d), Some(x)) = (unsafe { d.as_mut() }, unsafe { input(samples, n) }) else { return ERR_ARGUMENT };
    push(d, |d| d.push(x, sample_rate))
}

/// Same as `naia_detector_push_f32`, for 16-bit PCM.
///
/// # Safety
/// See `naia_detector_push_f32`.
#[no_mangle]
pub unsafe extern "C" fn naia_detector_push_i16(
    d: *mut NaiaDetector,
    samples: *const i16,
    n: usize,
    sample_rate: u32,
) -> i32 {
    // SAFETY: guaranteed by the caller.
    let (Some(d), Some(x)) = (unsafe { d.as_mut() }, unsafe { input(samples, n) }) else { return ERR_ARGUMENT };
    push(d, |d| d.push_i16(x, sample_rate))
}

/// Takes one detection. Returns 1 if there was one, 0 if not.
///
/// # Safety
/// `d` must come from `naia_detector_new`; `out` points to one `naia_detection`.
#[no_mangle]
pub unsafe extern "C" fn naia_detector_next(d: *mut NaiaDetector, out: *mut NaiaDetection) -> i32 {
    // SAFETY: guaranteed by the caller.
    let Some(d) = (unsafe { d.as_mut() }) else { return ERR_ARGUMENT };
    if out.is_null() || !out.is_aligned() {
        return ERR_ARGUMENT;
    }
    let Some(hit) = d.pending.pop_front() else { return 0 };
    // SAFETY: guaranteed by the caller.
    unsafe { out.write(NaiaDetection { at_ms: hit.at.as_millis() as u64, score: hit.score }) };
    1
}

/// Highest score (0 to 1) since the last call.
///
/// # Safety
/// `d` must be NULL or come from `naia_detector_new`.
#[no_mangle]
pub unsafe extern "C" fn naia_detector_take_peak(d: *mut NaiaDetector) -> f32 {
    // SAFETY: guaranteed by the caller.
    unsafe { d.as_mut() }.map_or(0.0, |d| d.detector.take_peak())
}

/// Starts over and drops detections that were not taken yet.
///
/// # Safety
/// `d` must be NULL or come from `naia_detector_new`.
#[no_mangle]
pub unsafe extern "C" fn naia_detector_reset(d: *mut NaiaDetector) {
    // SAFETY: guaranteed by the caller.
    if let Some(d) = unsafe { d.as_mut() } {
        guard((), || d.detector.reset());
        d.pending.clear();
    }
}

/// # Safety
/// `d` must be NULL, or come from `naia_detector_new` and not be freed yet.
#[no_mangle]
pub unsafe extern "C" fn naia_detector_free(d: *mut NaiaDetector) {
    if !d.is_null() {
        // SAFETY: guaranteed by the caller.
        drop(unsafe { Box::from_raw(d) });
    }
}

#[cfg(test)]
mod tests;
