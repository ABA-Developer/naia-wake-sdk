//! Linux microphone through `arecord`, so that this program does not have to link to ALSA.
use std::ffi::OsString;
use std::io;
use std::os::unix::process::CommandExt;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use super::{Device, Ended};
use crate::audio::{read_pcm, Status};

pub struct Microphone {
    device: Option<OsString>,
    rate: u32,
    running: Mutex<Running>,
}

struct Running {
    child: Option<(Child, Instant)>,
    stopped: bool,
}

impl Microphone {
    pub fn new(device: Option<OsString>, rate: u32) -> Self {
        // With `-q`, arecord does not warn when a hw device delivers a different rate than requested.
        if device.as_ref().is_some_and(|d| d.to_string_lossy().starts_with("hw:")) {
            eprintln!(
                "microphone: hw devices do not convert the sample rate; if the wake phrase is not detected, use plughw"
            );
        }
        Self { device, rate, running: Mutex::new(Running { child: None, stopped: false }) }
    }

    /// Passes on audio (mono PCM16 and its rate) until the connection ends. `None` if the program is stopping.
    pub fn listen(&self, status: &Status, mut on_audio: impl FnMut(&[i16], u32)) -> Result<Option<Ended>, String> {
        let Some(pcm) = self.start()? else { return Ok(None) };
        let heard = read_pcm(pcm, status, |pcm| on_audio(pcm, self.rate)).unwrap_or(false);
        self.reap();
        let ended = Ended { why: "arecord stopped".into(), heard };
        Ok((!self.lock().stopped).then_some(ended))
    }

    pub fn stop(&self) {
        self.lock().stopped = true;
        self.reap();
    }

    /// USB drivers sometimes hang without an error. After the kill, `listen` returns and can be called again.
    pub fn stop_if_stalled(&self, status: &Status) {
        if let Some((child, since)) = &mut self.lock().child {
            if status.is_stalled(*since) {
                let _ = child.kill();
            }
        }
    }

    fn start(&self) -> Result<Option<ChildStdout>, String> {
        let mut running = self.lock();
        if running.stopped {
            return Ok(None);
        }
        let mut command = Command::new("arecord");
        command.args(["-q", "-t", "raw", "-f", "S16_LE", "-c", "1", "-r"]).arg(self.rate.to_string());
        if let Some(device) = &self.device {
            command.arg("-D").arg(device);
        }
        // Its own process group: Ctrl-C in a terminal only reaches this program, which then stops arecord.
        command.stdin(Stdio::null()).stdout(Stdio::piped()).process_group(0);
        let mut child = command.spawn().map_err(explain)?;
        let pcm = child.stdout.take();
        running.child = Some((child, Instant::now()));
        Ok(pcm)
    }

    fn reap(&self) {
        if let Some((mut child, _)) = self.lock().child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn lock(&self) -> MutexGuard<'_, Running> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn explain(error: io::Error) -> String {
    match error.kind() {
        io::ErrorKind::NotFound => {
            "arecord not found. Install the alsa-utils package, for example: sudo apt install alsa-utils".into()
        }
        _ => format!("cannot run arecord: {error}"),
    }
}

pub fn devices() -> Result<Vec<Device>, String> {
    let output = Command::new("arecord").arg("-L").stdin(Stdio::null()).output().map_err(explain)?;
    if !output.status.success() {
        return Err(format!("arecord -L failed: {}", String::from_utf8_lossy(&output.stderr).trim()));
    }
    Ok(parse(&String::from_utf8_lossy(&output.stdout)))
}

/// Output of `arecord -L`: a name at the start of a line, then its description on indented lines.
fn parse(list: &str) -> Vec<Device> {
    let mut devices: Vec<Device> = Vec::new();
    for line in list.lines() {
        if !line.starts_with(char::is_whitespace) {
            devices.push(Device { name: line.trim_end().into(), description: String::new() });
        } else if let Some(device) = devices.last_mut().filter(|d| d.description.is_empty()) {
            device.description = line.trim().into(); // the first line contains the card name
        }
    }
    // The rest are other names for the same microphones, without rate conversion or with only some of the channels.
    devices.retain(|d| matches!(d.name.as_str(), "default" | "pipewire" | "pulse") || d.name.starts_with("plughw:"));
    devices
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_usable_devices_are_listed() {
        let list = "\
null
    Discard all samples (playback) or generate zero samples (capture)
default
hw:CARD=Device,DEV=0
    USB PnP Sound Device, USB Audio
    Direct hardware device without any conversions
plughw:CARD=Device,DEV=0
    USB PnP Sound Device, USB Audio
    Hardware device with all software conversions
sysdefault:CARD=Device
    USB PnP Sound Device, USB Audio
    Default Audio Device
";
        let device = |name: &str, description: &str| Device { name: name.into(), description: description.into() };
        let want = [device("default", ""), device("plughw:CARD=Device,DEV=0", "USB PnP Sound Device, USB Audio")];
        assert_eq!(parse(list), want);
        assert_eq!(parse(""), []);
    }
}
