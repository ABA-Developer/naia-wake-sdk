//! Measures how fast the engine runs on this device, using generated audio.
//!
//!   cargo run --release -p naia-wake --example speed
use std::time::{Duration, Instant};

use naia_wake::{Config, Detector, Model};

const RATE: usize = 16_000;
/// The engine runs once per 320 ms of audio, so one chunk of this size is one step.
const STEP: usize = RATE * 320 / 1000;
const SECONDS: usize = 60;

/// Noise that rises and falls four times per second, roughly the rhythm of syllables.
fn audio() -> Vec<f32> {
    let mut seed = 1u32;
    (0..RATE * SECONDS)
        .map(|i| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = (seed >> 16) as f32 / 32_768.0 - 1.0;
            let beat = (i as f32 / RATE as f32 * 4.0 * std::f32::consts::TAU).sin();
            noise * 0.2 * beat.max(0.0)
        })
        .collect()
}

fn main() -> Result<(), naia_wake::Error> {
    let start = Instant::now();
    let model = Model::bundled();
    let load = start.elapsed();

    let audio = audio();
    let mut steps: Vec<Duration> = Vec::new();
    // Report the fastest pass, because other programs can only slow it down.
    let mut best = Duration::MAX;
    for _ in 0..3 {
        let mut wake = Detector::new(&model, Config::default());
        let mut total = Duration::ZERO;
        for chunk in audio.chunks_exact(STEP) {
            let start = Instant::now();
            wake.push(chunk, RATE as u32)?;
            let time = start.elapsed();
            total += time;
            steps.push(time);
        }
        best = best.min(total);
    }
    steps.sort();
    let ms = |d: Duration| d.as_secs_f64() * 1e3;
    println!("model load        {:8.2} ms", ms(load));
    println!(
        "per second        {:8.2} ms ({:.2}% of one core)",
        ms(best) / SECONDS as f64,
        ms(best) / SECONDS as f64 / 10.0
    );
    println!(
        "one step          {:8.2} ms median, {:.2} ms p99",
        ms(steps[steps.len() / 2]),
        ms(steps[steps.len() * 99 / 100])
    );
    Ok(())
}
