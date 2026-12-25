//! The `wav` command: tests recordings.
use std::path::{Path, PathBuf};
use std::time::Duration;

use hound::{SampleFormat, WavReader};
use naia_wake::{Config, Detector, Model};

const LEAD: Duration = Duration::from_millis(500);
const TAIL: Duration = Duration::from_millis(1600);
/// Read in pieces, so that recordings of many hours do not fill the RAM of a small device.
const CHUNK: usize = 8192;

pub fn run(files: &[PathBuf]) -> Result<(), String> {
    let model = Model::bundled();
    let mut failed = 0;
    for path in files {
        match check(&model, path) {
            Ok(line) => println!("{}: {line}", path.display()),
            Err(why) => {
                eprintln!("{}: {why}", path.display());
                failed += 1;
            }
        }
    }
    if failed > 0 {
        return Err(format!("{failed} of {} files could not be read", files.len()));
    }
    Ok(())
}

fn check(model: &Model, path: &Path) -> Result<String, Box<dyn std::error::Error>> {
    let mut wav = WavReader::open(path)?;
    let spec = wav.spec();
    let channels = usize::from(spec.channels);
    let mut samples: Box<dyn Iterator<Item = hound::Result<f32>>> = match spec.sample_format {
        SampleFormat::Float => Box::new(wav.samples::<f32>()),
        SampleFormat::Int => {
            let scale = 1.0 / (1u64 << (spec.bits_per_sample - 1)) as f32;
            Box::new(wav.samples::<i32>().map(move |v| v.map(|v| v as f32 * scale)))
        }
    };

    let mut wake = Detector::new(model, Config::default());
    let silence = |d: Duration| vec![0.0; (d.as_secs_f64() * f64::from(spec.sample_rate)) as usize];
    let mut hits = wake.push(&silence(LEAD), spec.sample_rate)?;
    loop {
        let chunk = samples.by_ref().take(CHUNK * channels).collect::<Result<Vec<_>, _>>()?;
        if chunk.is_empty() {
            break;
        }
        let mono: Vec<f32> = chunk.chunks(channels).map(|c| c.iter().sum::<f32>() / channels as f32).collect();
        hits.extend(wake.push(&mono, spec.sample_rate)?);
    }
    hits.extend(wake.push(&silence(TAIL), spec.sample_rate)?);

    let times: Vec<_> = hits.iter().map(|h| format!("{:.2}s", h.at.saturating_sub(LEAD).as_secs_f64())).collect();
    let times = if times.is_empty() { "no wake phrase".into() } else { times.join(" ") };
    Ok(format!("{times}, highest score {:.2}", wake.take_peak()))
}
