//! Calls the C ABI the way other languages do: only raw pointers and error codes.
use std::fs;
use std::path::PathBuf;
use std::ptr::{null, null_mut};

use super::*;

const HAI_NAIA: &str = "wake/00_hai-naia_l1";

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn model_bytes() -> Vec<u8> {
    fs::read(root().join("models/naia-wake.naia")).unwrap()
}

/// (sample rate, samples) of a WAV clip, plus 1.6 seconds of silence.
fn clip(name: &str) -> (u32, Vec<i16>) {
    let wav = fs::read(root().join(format!("testdata/clips/{name}.wav"))).unwrap();
    assert_eq!(&wav[36..40], b"data");
    let rate = u32::from_le_bytes(wav[24..28].try_into().unwrap());
    let mut pcm: Vec<i16> = wav[44..].chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect();
    pcm.resize(pcm.len() + rate as usize * 8 / 5, 0);
    (rate, pcm)
}

fn load(bytes: &[u8]) -> (*mut NaiaModel, i32) {
    let mut error = 7;
    // SAFETY: the slice and `error` are valid during the call.
    let model = unsafe { naia_model_new(bytes.as_ptr(), bytes.len(), &mut error) };
    (model, error)
}

fn good_model() -> *mut NaiaModel {
    let (model, error) = load(&model_bytes());
    assert!(!model.is_null() && error == 0);
    model
}

fn drain(d: *mut NaiaDetector) -> Vec<(u64, f32)> {
    let mut hits = Vec::new();
    let mut out = NaiaDetection { at_ms: 0, score: 0.0 };
    // SAFETY: `d` is still alive and `out` is valid.
    while unsafe { naia_detector_next(d, &mut out) } == 1 {
        hits.push((out.at_ms, out.score));
    }
    hits
}

#[test]
fn full_flow() {
    let model = good_model();
    // SAFETY: all pointers come from this ABI, and every object is freed once.
    unsafe {
        let a = naia_detector_new(model, 0, 0.0, 1500);
        let b = naia_detector_new(model, 2, 0.5, 1500);
        // The detectors keep working after their model is freed.
        naia_model_free(model);
        for (name, want) in [
            (HAI_NAIA, 1),
            ("other/02_hai-nadia_l1", 0),
            ("wake/06_halo-naia-tolong-dong_p2", 1),
            ("other/09_naia_u1", 0),
        ] {
            let (rate, pcm) = clip(name);
            // The audio is sent through `naia_alloc` memory, like a WASM host does.
            let buffer = naia_alloc(1024).cast::<i16>();
            let mut pending = 0;
            for c in pcm.chunks(512) {
                buffer.copy_from_nonoverlapping(c.as_ptr(), c.len());
                pending = naia_detector_push_i16(a, buffer, c.len(), rate);
                assert!(pending >= 0, "{name}: {pending}");
            }
            naia_dealloc(buffer.cast(), 1024);
            let float: Vec<f32> = pcm.iter().map(|v| f32::from(*v) / 32_768.0).collect();
            assert_eq!(naia_detector_push_f32(b, float.as_ptr(), float.len(), rate), want, "{name}");
            let hits = drain(a);
            assert_eq!((hits.len(), pending), (want as usize, want), "{name}");
            assert_eq!(hits, drain(b), "{name}");
            assert!(naia_detector_take_peak(a) > 0.0);
            assert_eq!(naia_detector_take_peak(a), 0.0);
            naia_detector_reset(a);
            naia_detector_reset(b);
        }
        naia_detector_free(a);
        naia_detector_free(b);
    }
}

#[test]
fn reset_drops_pending_detections() {
    let model = good_model();
    let (rate, pcm) = clip(HAI_NAIA);
    // SAFETY: see `full_flow`.
    unsafe {
        let d = naia_detector_new(model, 0, 0.0, 1500);
        assert_eq!(naia_detector_push_i16(d, pcm.as_ptr(), pcm.len(), rate), 1);
        naia_detector_reset(d);
        assert!(drain(d).is_empty());
        naia_detector_free(d);
        naia_model_free(model);
    }
}

#[test]
fn model_errors() {
    let good = model_bytes();
    let mut version = good.clone();
    version[4] = 9;
    for (bytes, want) in [
        (&good[..good.len() / 2], ERR_INVALID_MODEL),
        (b"version https://git-lfs.github.com/spec/v1", ERR_INVALID_MODEL),
        (&[], ERR_INVALID_MODEL),
        (&version, ERR_MODEL_VERSION),
    ] {
        assert_eq!(load(bytes), (null_mut(), want));
    }
    let mut error = 0;
    // SAFETY: NULL is rejected before it is read, and `error` may be NULL.
    unsafe {
        assert!(naia_model_new(null(), 100, &mut error).is_null());
        assert_eq!(error, ERR_ARGUMENT);
        assert!(naia_model_new(null(), 100, null_mut()).is_null());
        assert!(naia_model_new(good.as_ptr(), usize::MAX, &mut error).is_null());
        assert_eq!(error, ERR_ARGUMENT);
    }
}

#[test]
fn push_errors() {
    let model = good_model();
    let silence = [0i16; 160];
    // SAFETY: wrong pointers are rejected before they are read; the rest is valid.
    unsafe {
        for (sensitivity, ok) in [(-1, false), (0, true), (1, true), (2, true), (3, false)] {
            let d = naia_detector_new(model, sensitivity, 0.5, 0);
            assert_eq!(!d.is_null(), ok, "{sensitivity}");
            naia_detector_free(d);
        }
        for threshold in [-0.1, 1.1, f32::NAN, f32::INFINITY] {
            assert!(naia_detector_new(model, 2, threshold, 0).is_null(), "{threshold}");
            let d = naia_detector_new(model, 0, threshold, 0);
            assert!(!d.is_null(), "the threshold only applies to sensitivity 2");
            naia_detector_free(d);
        }
        let d = naia_detector_new(model, 0, 0.0, 1500);
        let push = |p, n, rate| naia_detector_push_i16(d, p, n, rate);
        assert_eq!(push(silence.as_ptr(), 160, 7_999), ERR_SAMPLE_RATE);
        assert_eq!(push(silence.as_ptr(), 160, 192_001), ERR_SAMPLE_RATE);
        assert_eq!(push(null(), 160, 16_000), ERR_ARGUMENT);
        assert_eq!(push(silence.as_ptr(), usize::MAX, 16_000), ERR_ARGUMENT);
        assert_eq!(push(silence.as_ptr().byte_add(1), 10, 16_000), ERR_ARGUMENT);
        assert_eq!(push(null(), 0, 16_000), 0);
        assert_eq!(naia_detector_push_f32(d, [9.0f32].as_ptr(), 1, 16_000), ERR_SAMPLES_OUT_OF_RANGE);
        assert_eq!(naia_detector_push_f32(d, null(), 1, 16_000), ERR_ARGUMENT);
        assert_eq!(push(silence.as_ptr(), 160, 16_000), 0);
        assert_eq!(naia_detector_next(d, null_mut()), ERR_ARGUMENT);
        naia_detector_free(d);
        naia_model_free(model);
    }
}

#[test]
fn null_is_harmless() {
    let mut out = NaiaDetection { at_ms: 0, score: 0.0 };
    // SAFETY: NULL is a valid input for all of these functions.
    unsafe {
        assert!(naia_detector_new(null(), 0, 0.0, 0).is_null());
        assert_eq!(naia_detector_push_i16(null_mut(), [0].as_ptr(), 1, 16_000), ERR_ARGUMENT);
        assert_eq!(naia_detector_push_f32(null_mut(), [0.0].as_ptr(), 1, 16_000), ERR_ARGUMENT);
        assert_eq!(naia_detector_next(null_mut(), &mut out), ERR_ARGUMENT);
        assert_eq!(naia_detector_take_peak(null_mut()), 0.0);
        naia_detector_reset(null_mut());
        naia_detector_free(null_mut());
        naia_model_free(null_mut());
        naia_dealloc(null_mut(), 16);
    }
}

#[test]
fn alloc_is_aligned() {
    assert_eq!(naia_abi_version(), 1);
    for len in [0, 1, 1000] {
        let p = naia_alloc(len);
        assert!(!p.is_null() && p.addr() % ALIGN == 0);
        // SAFETY: `p` comes from `naia_alloc` with the same length.
        unsafe {
            p.write_bytes(0xaa, len);
            naia_dealloc(p, len);
        }
    }
    assert!(naia_alloc(usize::MAX).is_null());
}

/// Settings and time units must reach the core crate unchanged.
#[test]
fn same_result_as_the_rust_api() {
    let model = good_model();
    let core = Model::from_bytes(&model_bytes()).unwrap();
    let (rate, mut pcm) = clip(HAI_NAIA);
    pcm.extend(clip("wake/00_hai-naia_l1").1);
    let mut seen = Vec::new();
    for (code, sensitivity, cooldown) in [
        (0, Sensitivity::Normal, 1_500),
        (1, Sensitivity::High, 1_500),
        (2, Sensitivity::Threshold(0.9), 1_500),
        (0, Sensitivity::Normal, 100_000),
    ] {
        let config = Config::default().with_sensitivity(sensitivity).with_cooldown(Duration::from_millis(cooldown));
        let want = Detector::new(&core, config).push_i16(&pcm, rate).unwrap();
        let want: Vec<_> = want.iter().map(|h| (h.at.as_millis() as u64, h.score)).collect();
        // SAFETY: see `full_flow`.
        let got = unsafe {
            let d = naia_detector_new(model, code, 0.9, cooldown as u32);
            assert_eq!(naia_detector_push_i16(d, pcm.as_ptr(), pcm.len(), rate), want.len() as i32);
            let got = drain(d);
            naia_detector_free(d);
            got
        };
        assert_eq!(got, want);
        assert!(!seen.contains(&got), "settings {code}/{cooldown} do not change the result, so they are not tested");
        seen.push(got);
    }
    // SAFETY: freed once.
    unsafe { naia_model_free(model) };
}

/// A panic must not cross over, and the detector must be usable again from the start.
#[test]
fn panic_becomes_an_error_and_resets() {
    let core = Model::from_bytes(&model_bytes()).unwrap();
    let mut d = NaiaDetector { detector: Detector::new(&core, Config::default()), pending: VecDeque::new() };
    let (rate, pcm) = clip(HAI_NAIA);
    let fail = |d: &mut Detector| {
        d.push_i16(&pcm[..pcm.len() / 3], rate).unwrap();
        panic!("on purpose, for the test")
    };
    assert_eq!(push(&mut d, fail), ERR_INTERNAL);
    let again = d.detector.push_i16(&pcm, rate).unwrap();
    assert_eq!(again, Detector::new(&core, Config::default()).push_i16(&pcm, rate).unwrap());
}

/// The numbers in the header must match the ones here.
#[test]
fn header_matches() {
    let header = include_str!("../include/naia_wake.h");
    for (name, value) in [
        ("NAIA_ERR_ARGUMENT", ERR_ARGUMENT),
        ("NAIA_ERR_SAMPLE_RATE", ERR_SAMPLE_RATE),
        ("NAIA_ERR_SAMPLES_OUT_OF_RANGE", ERR_SAMPLES_OUT_OF_RANGE),
        ("NAIA_ERR_INVALID_MODEL", ERR_INVALID_MODEL),
        ("NAIA_ERR_MODEL_VERSION", ERR_MODEL_VERSION),
        ("NAIA_ERR_INTERNAL", ERR_INTERNAL),
    ] {
        assert!(header.contains(&format!("{name} = {value}")), "{name}");
    }
}
