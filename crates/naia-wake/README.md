# NAIA Wake for Rust

The SDK core: detects the wake phrase "Hi/Halo NAIA" in an audio stream, without internet and without dependencies.
Needs Rust 1.85 or later.

## Install

```toml
[dependencies]
naia-wake = { git = "https://github.com/ABA-Developer/naia-wake-sdk.git", tag = "v1.2.0" }

# Without optimisation, the engine is slower than real time in a plain `cargo run`.
[profile.dev.package.naia-wake]
opt-level = 3
```

## Quick start

```rust
use naia_wake::{Config, Detector, Model};

fn main() -> Result<(), naia_wake::Error> {
    let model = Model::bundled(); // once; cheap to clone
    let mut wake = Detector::new(&model, Config::default()); // one per audio stream

    let pcm = vec![0i16; 1_600]; // mono PCM16 from a microphone or the network, in any size
    for hit in wake.push_i16(&pcm, 16_000)? {
        println!("NAIA called at {:?}, score {:.0}%", hit.at, hit.score * 100.0);
    }
    Ok(())
}
```

To change the settings:

```rust
use naia_wake::{Config, Sensitivity};
use std::time::Duration;

let config = Config::default()
    .with_sensitivity(Sensitivity::High) // or Sensitivity::Threshold(0.6)
    .with_cooldown(Duration::from_secs(3));
```

## API

| Function | Purpose |
|---|---|
| `Model::bundled()` | The model embedded in the program |
| `Model::from_bytes(bytes)` | A model from the contents of a `.naia` file |
| `Detector::new(&model, config)` | A detector for one audio stream |
| `Detector::push(samples, rate)` | Send mono float audio, -1 to 1 |
| `Detector::push_i16(samples, rate)` | Send mono PCM16 |
| `Detector::take_peak()` | Highest score since the last call, for meters and logs |
| `Detector::reset()` | Start over, when the audio stream was interrupted |

The errors are `UnsupportedSampleRate`, `SamplesOutOfRange` (usually PCM16 that was not divided by 32768),
`InvalidModel`, and `UnsupportedModelVersion`. If `push` fails, the audio of that call is ignored and the detector stays
usable. For details about each function, run `cargo doc --open -p naia-wake`.

## Things to know

- **Many streams:** many `Detector`s on any thread share one `Model`. One stream uses about 8 ms of CPU per second of
  audio on Intel (AVX2) and 9 ms on a Mac M2.
- **Without the embedded model:** `default-features = false` saves 5.9 MB. You then load the model through
  `Model::from_bytes` from `models/naia-wake.naia`.
- **Other languages:** Go, Node.js, Python, and Flutter have [their own packages](../../README.md). For anything else,
  use the C ABI in [`naia_wake.h`](../naia-wake-ffi/include/naia_wake.h).

The [main README](../../README.md) explains scores, accuracy, limits, and the licence.
