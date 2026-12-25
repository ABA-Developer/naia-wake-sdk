//! Detects the wake phrase "Hi/Halo NAIA" in an audio stream. Offline, no dependencies, and no audio is stored.
//!
//! ```no_run
//! use naia_wake::{Config, Detector, Model};
//!
//! let model = Model::bundled();
//! let mut wake = Detector::new(&model, Config::default());
//!
//! // Call this repeatedly with chunks of mono audio, of any size and at any sample rate.
//! let audio: Vec<i16> = vec![0; 1600];
//! for hit in wake.push_i16(&audio, 16_000)? {
//!     println!("NAIA called at {:?}, score {:.0}%", hit.at, hit.score * 100.0);
//! }
//! # Ok::<(), naia_wake::Error>(())
//! ```
//!
//! - One [`Model`] is shared by many [`Detector`]s, on any thread.
//! - One [`Detector`] per audio stream (one microphone, one meeting participant).
//! - This library does not open a microphone, a network connection, or a thread. The audio comes from your application.
//! - The 5.9 MB model is embedded. With `default-features = false` you load it yourself through [`Model::from_bytes`],
//!   from the file `models/naia-wake.naia`.
//! - Without compiler optimisation the engine is slower than real time. For a plain `cargo run`, add
//!   `[profile.dev.package.naia-wake]` with `opt-level = 3` to the `Cargo.toml` of your application.
#![deny(unsafe_op_in_unsafe_fn)]
#![warn(missing_docs)]

mod config;
mod detector;
mod engine;
mod error;
mod fbank;
mod model;
mod resample;

pub use config::{Config, Sensitivity};
pub use detector::{Detection, Detector};
pub use error::Error;
pub use model::Model;

/// The code examples in the README are also tested by `cargo test`.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;
