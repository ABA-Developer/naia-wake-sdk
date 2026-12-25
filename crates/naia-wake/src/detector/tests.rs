//! Tests against the ONNX Runtime reference and the voice clips in `testdata/`.
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::*;
use crate::engine::{Engine, Scratch, Step};

fn testdata() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata")
}

struct Clip {
    name: String,
    rate: u32,
    audio: Vec<f32>, // clip + 1.6 seconds of silence
    hits: usize,     // the correct number of detections
}

/// 40 clips, sorted by voice. Those in `wake/` must trigger once, those in `other/` must not trigger.
fn clips() -> Vec<Clip> {
    let mut clips = Vec::new();
    for (folder, hits) in [("wake", 1), ("other", 0)] {
        for file in fs::read_dir(testdata().join("clips").join(folder)).unwrap() {
            let path = file.unwrap().path();
            let name = path.file_stem().unwrap().to_string_lossy().into_owned();
            let mut wav = hound::WavReader::open(&path).unwrap();
            let spec = wav.spec();
            assert_eq!((spec.channels, spec.bits_per_sample), (1, 16), "{name}");
            let mut audio: Vec<f32> = wav.samples::<i16>().map(|v| f32::from(v.unwrap()) / 32_768.0).collect();
            audio.resize(audio.len() + spec.sample_rate as usize * 8 / 5, 0.0);
            clips.push(Clip { name, rate: spec.sample_rate, audio, hits });
        }
    }
    clips.sort_by_key(|c| c.name.rsplit_once('_').map(|(text, voice)| (voice.to_string(), text.to_string())));
    assert_eq!(clips.len(), 40);
    clips
}

/// All clips joined as if they came from one microphone, after half a second of silence.
fn stream() -> (u32, Vec<f32>) {
    let clips = clips();
    let rate = clips[0].rate;
    assert!(clips.iter().all(|c| c.rate == rate));
    let mut audio = vec![0.0; rate as usize / 2];
    clips.iter().for_each(|c| audio.extend_from_slice(&c.audio));
    (rate, audio)
}

fn detector() -> Detector {
    Detector::new(&Model::bundled(), Config::default())
}

fn logits(audio: &[f32], rate: u32, chunk: usize) -> Vec<f32> {
    let mut d = detector();
    let mut out = Vec::new();
    for c in audio.chunks(chunk) {
        d.feed(c, rate);
        while let Some(scores) = d.next_scores() {
            out.extend(scores);
        }
    }
    out
}

fn read_f32(path: &Path) -> Vec<f32> {
    fs::read(path).unwrap().chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect()
}

/// The scores of this engine must match ONNX Runtime. The reference values are in `testdata/golden`.
#[test]
fn matches_onnx_runtime() {
    let (rate, audio) = stream();
    let (got, want) = (logits(&audio, rate, 512), read_f32(&testdata().join("golden/clips.logits")));
    assert_eq!(got.len(), want.len());
    let diff = got.iter().zip(&want).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
    println!("{} scores, largest difference {diff:.6}", got.len());
    assert!(diff < 1e-3, "largest difference {diff}");
}

#[test]
fn each_clip_alone() {
    for c in clips() {
        let mut d = detector();
        d.push(&vec![0.0; c.rate as usize / 2], c.rate).unwrap();
        let hits: usize = c.audio.chunks(512).map(|x| d.push(x, c.rate).unwrap().len()).sum();
        assert_eq!(hits, c.hits, "{}", c.name);
    }
}

/// Like a microphone: the listener remembers earlier sound, and that can change the result for the same clip.
#[test]
fn clips_in_one_stream() {
    let mut d = detector();
    let wrong: Vec<_> = clips()
        .into_iter()
        .filter(|c| c.audio.chunks(512).map(|x| d.push(x, c.rate).unwrap().len()).sum::<usize>() != c.hits)
        .map(|c| c.name)
        .collect();
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// The detection time must not depend on the chunk size.
#[test]
fn chunk_size_does_not_matter() {
    let (rate, audio) = stream();
    let run = |chunk: usize| {
        let mut d = detector();
        audio.chunks(chunk).flat_map(|c| d.push(c, rate).unwrap()).collect::<Vec<_>>()
    };
    let whole = run(audio.len());
    assert_eq!(whole.len(), 16);
    assert!(whole.windows(2).all(|w| w[1].at > w[0].at + Duration::from_secs(1)));
    for chunk in [171, 480, 4096, rate as usize] {
        assert_eq!(run(chunk), whole, "chunk {chunk}");
    }
}

/// CPUs without AVX2 use another code path; the scores must stay the same.
#[test]
fn every_simd_path_agrees() {
    let (rate, audio) = stream();
    let mut d = detector();
    d.feed(&audio, rate);
    let engine = &d.model.0.engine;
    let run = |step: Step| {
        let (mut state, mut scratch, mut scores) = (engine.state(), Scratch::new(), Vec::new());
        for i in (0..=d.features.len() - WINDOW * MEL).step_by(HOP * MEL) {
            scores.extend(step(engine, &mut state, &mut scratch, &d.features[i..][..WINDOW * MEL]));
        }
        scores
    };
    let want = read_f32(&testdata().join("golden/clips.logits"));
    for (name, step) in Engine::paths() {
        let got = run(step);
        assert_eq!(got.len(), want.len());
        let diff = got.iter().zip(&want).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
        println!("{name}: largest difference from ONNX Runtime {diff:.6}");
        assert!(diff < 1e-3, "{name}: difference {diff}");
    }
}

/// Chunks of 512 samples through `push`.
fn listen(d: &mut Detector, audio: &[f32], rate: u32) -> Vec<Detection> {
    audio.chunks(512).flat_map(|c| d.push(c, rate).unwrap()).collect()
}

/// The first four clips: two wake phrases and two similar phrases.
fn short_stream() -> (u32, Vec<f32>) {
    let clips = clips();
    (clips[0].rate, clips[..4].iter().flat_map(|c| c.audio.clone()).collect())
}

#[test]
fn i16_equals_float() {
    let (rate, audio) = short_stream();
    let pcm: Vec<i16> = audio.iter().map(|v| (v * 32_768.0) as i16).collect();
    let mut d = detector();
    let hits: Vec<_> = pcm.chunks(512).flat_map(|c| d.push_i16(c, rate).unwrap()).collect();
    assert_eq!(hits, listen(&mut detector(), &audio, rate));
    assert_eq!(hits.len(), 2);
}

#[test]
fn nan_is_silence() {
    let (rate, clean) = short_stream();
    for rate in [rate, RATE] {
        let (mut nan, mut zero) = (clean.clone(), clean.clone());
        for i in (0..clean.len()).step_by(997) {
            nan[i] = f32::NAN;
            zero[i] = 0.0;
        }
        let (mut a, mut b) = (detector(), detector());
        assert_eq!(listen(&mut a, &nan, rate), listen(&mut b, &zero, rate));
        let peak = a.take_peak();
        assert!(peak > 0.0 && peak == b.take_peak(), "{peak}");
    }
}

/// A failed or empty call must not leave a trace.
#[test]
fn errors_do_not_disturb_the_stream() {
    let (rate, audio) = short_stream();
    let want = listen(&mut detector(), &audio, rate);
    let mut d = detector();
    let mut hits = Vec::new();
    let mut inf = vec![0.1; 700];
    inf[699] = f32::INFINITY;
    for c in audio.chunks(512) {
        assert_eq!(d.push(&inf, rate), Err(Error::SamplesOutOfRange));
        assert_eq!(d.push(&[f32::NEG_INFINITY], rate), Err(Error::SamplesOutOfRange));
        let unscaled: Vec<f32> = c.iter().map(|v| v.abs() * 32_768.0 + 9.0).collect();
        assert_eq!(d.push(&unscaled, rate), Err(Error::SamplesOutOfRange));
        for hz in [0, 7_999, 192_001, u32::MAX] {
            assert_eq!(d.push(c, hz), Err(Error::UnsupportedSampleRate(hz)));
            assert_eq!(d.push_i16(&[1; 9], hz), Err(Error::UnsupportedSampleRate(hz)));
        }
        assert_eq!(d.push(&[], rate), Ok(vec![]));
        assert_eq!(d.push_i16(&[], rate), Ok(vec![]));
        hits.extend(d.push(c, rate).unwrap());
    }
    assert_eq!(hits, want);
}

#[test]
fn edge_sample_rates_work() {
    for rate in [8_000, 11_025, 22_050, 44_100, 48_000, 96_000, 192_000] {
        let mut d = detector();
        assert_eq!(d.push(&vec![0.0; rate as usize], rate), Ok(vec![]), "{rate}");
        assert!(d.take_peak() > 0.0, "{rate}: no score");
    }
}

/// The microphone can change in the middle of a meeting. The clip doubles its sample rate partway through the phrase.
#[test]
fn sample_rate_may_change_mid_stream() {
    for c in clips().iter().filter(|c| c.hits == 1) {
        let (first, rest) = c.audio.split_at(c.rate as usize * 3 / 4);
        let double: Vec<f32> =
            rest.iter().zip(rest.iter().skip(1).chain([&0.0])).flat_map(|(a, b)| [*a, (a + b) / 2.0]).collect();
        let mut d = detector();
        d.push(&vec![0.0; RATE as usize / 2], RATE).unwrap();
        let mut hits = listen(&mut d, first, c.rate);
        hits.extend(listen(&mut d, &double, c.rate * 2));
        assert_eq!(hits.len(), 1, "{}", c.name);
    }
}

/// Going back to an earlier sample rate after another one: the tail of the old audio must not come out.
#[test]
fn resampler_forgets_after_rate_change() {
    let mut d = detector();
    d.push(&[0.5; 4800], 48_000).unwrap();
    d.push(&[0.0; 1600], RATE).unwrap();
    d.push(&[0.0; 4800], 48_000).unwrap();
    assert!(!d.audio.is_empty() && d.audio.iter().all(|v| *v == 0.0));
}

/// A long recording in one call must not pile up in memory.
#[test]
fn one_long_push_uses_bounded_memory() {
    let mut d = detector();
    d.push_i16(&vec![0; RATE as usize * 60], RATE).unwrap();
    assert!(d.features.capacity() < 5 * 100 * MEL, "{}", d.features.capacity());
    assert!(d.pcm.capacity() < 2 * RATE as usize, "{}", d.pcm.capacity());
}

#[test]
fn reset_equals_new() {
    let (rate, audio) = short_stream();
    let want = listen(&mut detector(), &audio, rate);
    let mut d = detector();
    listen(&mut d, &audio[..audio.len() / 3], rate);
    d.reset();
    assert_eq!(d.take_peak(), 0.0);
    assert_eq!(listen(&mut d, &audio, rate), want);
}

#[test]
fn take_peak_starts_over() {
    let (rate, audio) = short_stream();
    let mut d = detector();
    assert_eq!(d.take_peak(), 0.0);
    let best = listen(&mut d, &audio, rate).iter().map(|h| h.score).fold(0.0, f32::max);
    let peak = d.take_peak();
    assert!(peak >= best && peak <= 1.0, "{peak} {best}");
    assert_eq!(d.take_peak(), 0.0);
}

#[test]
fn cooldown_limits_detections() {
    let (rate, audio) = short_stream();
    let run = |cooldown| {
        let config = Config::default().with_cooldown(cooldown);
        listen(&mut Detector::new(&Model::bundled(), config), &audio, rate)
    };
    let all = run(Duration::ZERO);
    assert!(all.len() >= 2);
    let gap = all[1].at - all[0].at;
    assert_eq!(run(gap)[1], all[1], "a gap that is exactly long enough must not block");
    let longer = run(gap + Duration::from_millis(FRAME_MS));
    assert_eq!(longer[0], all[0]);
    assert_ne!(longer.get(1), Some(&all[1]));
    // 2^64 milliseconds: becomes zero when cut down to u64.
    let huge = Duration::from_millis(u64::MAX) + Duration::from_millis(1);
    assert_eq!(run(huge), all[..1]);
}

#[test]
fn threshold_is_a_score() {
    let (rate, audio) = stream();
    let run = |s| listen(&mut Detector::new(&Model::bundled(), Config::default().with_sensitivity(s)), &audio, rate);
    let normal = run(Sensitivity::Normal);
    let high = run(Sensitivity::High);
    assert_eq!(run(Sensitivity::Threshold(0.5)), high); // the High threshold of this model is logit 0
    assert_eq!(run(Sensitivity::Threshold(f32::NAN)), high);
    let strict = run(Sensitivity::Threshold(0.99));
    assert_eq!(run(Sensitivity::Threshold(7.0)), strict);
    assert!(strict.iter().all(|h| h.score > 0.99) && strict.len() <= normal.len());
    let loose = run(Sensitivity::Threshold(0.01));
    assert_eq!(run(Sensitivity::Threshold(-1.0)), loose);
    assert!(loose.iter().all(|h| h.score > 0.01));
    // A low threshold is crossed earlier in the same wake phrase.
    assert!(loose[0].at <= normal[0].at);
    assert!(run(Sensitivity::High).len() >= normal.len());
}

/// The decision contract, with made-up scores: score n ends at n x 40 ms, and the first eight are ignored.
#[test]
fn decision_rules() {
    fn hits(d: &mut Detector, logits: &[f32]) -> Vec<u128> {
        logits.iter().filter_map(|l| d.decide(*l)).map(|h| h.at.as_millis()).collect()
    }
    let mut d = detector();
    assert_eq!(hits(&mut d, &[9.0; 30]), [360], "once while the score stays high");
    assert_eq!(hits(&mut d, &[-9.0, 9.0]), [0; 0], "less than 1.5 seconds");
    assert_eq!(hits(&mut d, &[-9.0; 14]), [0; 0]);
    assert_eq!(hits(&mut d, &[9.0; 5]), [47 * 40], "the 1.5 second cooldown is rounded up to 38 scores");
    d.reset();
    assert_eq!(hits(&mut d, &[9.0; 30]), [360], "reset starts everything over");
}

/// `at` is the moment the score crosses the threshold, computed from the ONNX Runtime reference scores.
#[test]
fn detection_time_matches_the_reference() {
    let (rate, audio) = stream();
    let logits = read_f32(&testdata().join("golden/clips.logits"));
    let hits = listen(&mut detector(), &audio, rate);
    assert_eq!(hits.len(), 16);
    for hit in hits {
        let n = (hit.at.as_millis() / 40) as usize;
        assert!(logits[n - 1] > 1.0 && logits[n - 2] <= 1.0, "{hit:?}: {:?}", &logits[n - 3..n + 1]);
    }
}

/// Slightly clipped audio (above 1) is normal and must be accepted.
#[test]
fn slightly_loud_audio_is_accepted() {
    assert_eq!(detector().push(&[1.5, -2.0, 7.9], RATE), Ok(vec![]));
}

/// A filter tail stuck at a value close to zero is treated as silence.
#[test]
fn almost_zero_is_silence() {
    for rate in [RATE, 48_000] {
        let (mut a, mut b) = (detector(), detector());
        a.feed(&vec![1e-40; rate as usize], rate);
        b.feed(&vec![0.0; rate as usize], rate);
        assert_eq!(a.features, b.features);
        assert!(a.audio.iter().all(|v| *v == 0.0));
    }
}

/// A score that is not a number must not count as a wake phrase.
#[test]
fn nan_score_is_not_a_detection() {
    let mut d = detector();
    assert!((0..100).all(|_| d.decide(f32::NAN).is_none()));
    assert!(d.decide(9.0).is_some());
}

/// 50 meeting participants, each on their own thread, with one model.
#[test]
fn fifty_detectors_share_one_model() {
    fn movable<T: Send>() {}
    fn shared<T: Send + Sync>() {}
    movable::<Detector>();
    shared::<Model>();

    let (rate, audio) = short_stream();
    let want = listen(&mut detector(), &audio, rate);
    let model = Model::bundled();
    let start = std::sync::Barrier::new(50);
    std::thread::scope(|s| {
        let threads: Vec<_> = (0..50)
            .map(|_| {
                let mut d = Detector::new(&model, Config::default()); // created here, used on another thread
                let (start, audio) = (&start, &audio);
                s.spawn(move || {
                    start.wait();
                    listen(&mut d, audio, rate)
                })
            })
            .collect();
        for t in threads {
            assert_eq!(t.join().unwrap(), want);
        }
    });
}

/// Helper for the parity check that compares this engine with ONNX Runtime. Writes the raw features and scores as
/// little-endian f32 to `features.f32` and `logits.f32`. NAIA_DUMP = output folder. NAIA_AUDIO = file with f32 mono
/// audio at 16 kHz; without it, the 40 clips joined together are used.
#[test]
#[ignore = "helper for the parity check, needs NAIA_DUMP"]
fn dump_for_parity() {
    let dir = PathBuf::from(std::env::var("NAIA_DUMP").expect("NAIA_DUMP is not set"));
    let (rate, audio) = std::env::var("NAIA_AUDIO").map_or_else(|_| stream(), |p| (RATE, read_f32(Path::new(&p))));
    let mut d = detector();
    let (mut features, mut scores) = (Vec::new(), Vec::new());
    for c in audio.chunks(1600) {
        let before = d.features.len();
        d.feed(c, rate);
        features.extend_from_slice(&d.features[before..]);
        while let Some(s) = d.next_scores() {
            scores.extend(s);
        }
    }
    let bytes = |v: &[f32]| v.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>();
    fs::write(dir.join("features.f32"), bytes(&features)).unwrap();
    fs::write(dir.join("logits.f32"), bytes(&scores)).unwrap();
}
