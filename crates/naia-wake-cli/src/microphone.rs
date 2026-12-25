//! Microphone: `arecord` on Linux, CoreAudio on macOS. Both have the same functions.
#[cfg(not(target_os = "macos"))]
mod arecord;
#[cfg(target_os = "macos")]
mod coreaudio;

#[cfg(not(target_os = "macos"))]
pub use arecord::{devices, Microphone};
#[cfg(target_os = "macos")]
pub use coreaudio::{devices, Microphone};

/// A microphone that can be chosen with `--device`.
#[derive(Debug, PartialEq)]
pub struct Device {
    pub name: String,
    pub description: String,
}

/// The end of one microphone connection.
pub struct Ended {
    pub why: String,
    /// There was audio, so the microphone did work.
    pub heard: bool,
}

/// The `devices` command: one microphone per line, with a tab between the name and the description.
pub fn list() -> Result<(), String> {
    let devices = devices()?;
    if devices.is_empty() {
        return Err("no microphone is connected".into());
    }
    for Device { name, description } in devices {
        println!("{}", format!("{name}\t{description}").trim_end());
    }
    Ok(())
}
