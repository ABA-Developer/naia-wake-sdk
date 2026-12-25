use std::path::Path;

use naia_wake::{Config, Detector, Model};

use super::*;

const RATE: u32 = 48_000;
/// Laptop noise in an ordinary room.
const NOISE: f32 = 0.002;

struct Clip {
    name: String,
    audio: Vec<f32>,
    greeting: bool,
}

/// 40 clips, ordered by voice, like the tests in `crates/naia-wake`.
fn clips() -> Vec<Clip> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../testdata/clips");
    let mut clips = Vec::new();
    for (folder, greeting) in [("wake", true), ("other", false)] {
        for file in std::fs::read_dir(dir.join(folder)).unwrap() {
            let path = file.unwrap().path();
            let name = path.file_stem().unwrap().to_string_lossy().into_owned();
            let mut wav = hound::WavReader::open(&path).unwrap();
            assert_eq!((wav.spec().sample_rate, wav.spec().channels), (RATE, 1), "{name}");
            let audio = wav.samples::<i16>().map(|v| f32::from(v.unwrap()) / 32_768.0).collect();
            clips.push(Clip { name, audio, greeting });
        }
    }
    clips.sort_by_key(|c| c.name.rsplit_once('_').map(|(text, voice)| (voice.to_string(), text.to_string())));
    assert_eq!(clips.len(), 40);
    clips
}

fn secs(s: f32) -> usize {
    (s * RATE as f32) as usize
}

/// White noise with RMS `level`, always the same so that the tests are repeatable.
fn noise(len: usize, level: f32) -> Vec<f32> {
    let mut x = 1u32;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x as f32 / u32::MAX as f32 * 2.0 - 1.0) * level * 3f32.sqrt()
        })
        .collect()
}

fn rms(x: &[f32]) -> f32 {
    (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
}

/// The same path as `listen` in session.rs. Returns (start second, utterance), and the second each detection came out.
fn run_with_hits(audio: &[f32], chunk: usize) -> (Vec<(f32, Utterance)>, Vec<f32>) {
    let mut detector = Detector::new(&Model::bundled(), Config::default());
    let mut speech = SpeechTracker::new();
    let (mut out, mut hits) = (Vec::new(), Vec::new());
    let mut fed = 0;
    for x in audio.chunks(chunk) {
        let hit = !detector.push(x, RATE).unwrap().is_empty();
        fed += x.len();
        hits.extend(hit.then_some(fed as f32 / RATE as f32));
        let duration = Duration::from_secs_f64(x.len() as f64 / f64::from(RATE));
        if let Some(u) = speech.push(rms(x), duration, detector.take_peak(), hit) {
            out.push((fed as f32 / RATE as f32 - u.age.as_secs_f32(), u));
        }
    }
    out.extend(speech.finish().map(|u| (fed as f32 / RATE as f32 - u.age.as_secs_f32(), u)));
    (out, hits)
}

fn run(audio: &[f32], chunk: usize) -> Vec<(f32, Utterance)> {
    run_with_hits(audio, chunk).0
}

/// Each clip must become one log line, with its own score and result.
fn each_clip_is_one_utterance(chunk: usize) {
    let clips = clips();
    let mut audio = vec![0.0; secs(2.0)];
    let mut starts = Vec::new();
    for c in &clips {
        starts.push(audio.len() as f32 / RATE as f32);
        audio.extend(&c.audio);
        audio.resize(audio.len() + secs(1.6), 0.0);
    }
    let background = noise(audio.len(), NOISE);
    audio.iter_mut().zip(background).for_each(|(a, n)| *a += n);

    let got = run(&audio, chunk);
    let mut found = got.iter();
    for (c, start) in clips.iter().zip(&starts) {
        let (at, u) = found.next().unwrap_or_else(|| panic!("{} is missing", c.name));
        assert!((at - start).abs() < 0.3, "{}: starts at {at}, expected {start}", c.name);
        assert_eq!(u.detected, c.greeting, "{}: {u:?}", c.name);
        assert_eq!(u.score > 0.5, c.greeting, "{}: {u:?}", c.name);
    }
    assert_eq!(found.next(), None);
}

#[test]
fn each_clip_is_one_utterance_mac_chunks() {
    each_clip_is_one_utterance(512);
}

#[test]
fn each_clip_is_one_utterance_medium_chunks() {
    each_clip_is_one_utterance(1600);
}

#[test]
fn each_clip_is_one_utterance_large_chunks() {
    each_clip_is_one_utterance(4096);
}

/// Speech without pauses: split every 20 seconds, and no wake phrase is lost.
#[test]
fn long_speech_is_split() {
    let mut audio = noise(secs(2.0), NOISE);
    for c in clips() {
        audio.extend(c.audio);
    }
    audio.extend(noise(secs(3.0), NOISE));
    let (got, hits) = run_with_hits(&audio, 512);
    let lengths: Vec<_> = got.windows(2).map(|w| w[1].0 - w[0].0).collect();
    assert!(got.len() >= 3 && lengths.iter().all(|s| *s < 20.1), "{lengths:?}");
    assert!(lengths[0] > 19.9, "{lengths:?}");
    assert!(hits.len() >= 10, "{hits:?}");
    for (i, (start, u)) in got.iter().enumerate() {
        let end = got.get(i + 1).map_or(f32::INFINITY, |next| next.0);
        let expected = hits.iter().any(|h| (*start..end).contains(&(h - SCORE_LAG.as_secs_f32())));
        assert_eq!(u.detected, expected, "{start}: {u:?}, detections {hits:?}");
    }
}

#[test]
fn noise_is_not_speech() {
    for level in [0.0, 0.0003, NOISE, 0.02] {
        assert_eq!(run(&noise(secs(30.0), level), 512), [], "noise {level}");
    }
}

/// A fan that suddenly starts may be mistaken for an utterance once, but must then count as noise.
#[test]
fn louder_noise_becomes_the_new_floor() {
    let mut audio = noise(secs(5.0), 0.001);
    audio.extend(noise(secs(60.0), 0.02));
    let got = run(&audio, 512);
    assert!(got.len() <= 1, "{got:?}");
}

const STEP: Duration = Duration::from_millis(10);

/// Steps of 10 ms with a constant RMS; a detection with score 0.9 comes out at step `hit`.
fn feed(t: &mut SpeechTracker, rms: f32, steps: usize, hit: Option<usize>) -> Vec<Utterance> {
    (0..steps)
        .filter_map(|i| {
            let hit = hit == Some(i);
            t.push(rms, STEP, if hit { 0.9 } else { 0.01 }, hit)
        })
        .collect()
}

#[test]
fn quiet_greeting_is_still_logged() {
    let mut t = SpeechTracker::new();
    assert_eq!(feed(&mut t, 0.002, 300, None), []);
    let got = feed(&mut t, 0.002, 300, Some(50));
    assert_eq!(got.len(), 1);
    assert!(got[0].detected && got[0].score == 0.9);
}

#[test]
fn late_detection_belongs_to_the_utterance_that_just_ended() {
    let mut t = SpeechTracker::new();
    feed(&mut t, 0.001, 200, None);
    feed(&mut t, 0.1, 80, None);
    let first = feed(&mut t, 0.001, 150, Some(41));
    feed(&mut t, 0.1, 80, None);
    let second = feed(&mut t, 0.001, 150, None);
    assert_eq!((first.len(), first[0].detected, first[0].score), (1, true, 0.9));
    assert_eq!((second.len(), second[0].detected, second[0].score), (1, false, 0.01));
}

/// There is no silence at the 20 second limit, so only the energy delay keeps a score in the right utterance.
#[test]
fn detection_just_after_the_split_belongs_to_the_first_part() {
    let mut t = SpeechTracker::new();
    feed(&mut t, 0.001, 200, None);
    // Speech with a short pause every second, so that the noise estimate stays at 0.001.
    let mut got = Vec::new();
    for second in 0..25 {
        got.extend(feed(&mut t, 0.1, 95, (second == 20).then_some(30)));
        got.extend(feed(&mut t, 0.001, 5, None));
    }
    got.extend(t.finish());
    let detected: Vec<_> = got.iter().map(|u| u.detected).collect();
    assert_eq!(detected, [true, false]);
}

#[test]
fn clicks_are_ignored() {
    let mut t = SpeechTracker::new();
    feed(&mut t, 0.001, 200, None);
    let mut got = feed(&mut t, 0.1, 5, None);
    got.extend(feed(&mut t, 0.001, 200, None));
    assert_eq!(got, []);
}

/// The user presses Stop right after a wake phrase is detected.
#[test]
fn finish_keeps_a_detected_greeting() {
    let mut t = SpeechTracker::new();
    feed(&mut t, 0.001, 200, None);
    feed(&mut t, 0.1, 80, Some(79));
    assert!(t.finish().is_some_and(|u| u.detected && u.score == 0.9));
    assert_eq!(t.finish(), None);
}

/// A clip that stays below the energy threshold the whole time, but is still recognised by the detector.
#[test]
fn real_greeting_below_the_threshold_is_logged() {
    let clip = clips().into_iter().find(|c| c.name == "01_halo-naia_l1").unwrap();
    let mut audio = noise(secs(2.0), 2e-5);
    audio.extend(clip.audio.iter().map(|v| v * 0.001));
    audio.extend(noise(secs(3.0), 2e-5));
    assert!(audio.chunks(512).all(|x| rms(x) < MIN_THRESHOLD));
    let got = run(&audio, 512);
    assert!(matches!(got[..], [(_, Utterance { detected: true, .. })]), "{got:?}");
}
