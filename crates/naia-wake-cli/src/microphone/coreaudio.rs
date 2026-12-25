//! macOS microphone through CoreAudio.
use std::ffi::OsString;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Error, ErrorKind, FromSample, Sample, SampleFormat, SizedSample, Stream, StreamConfig};

use super::{Device, Ended};
use crate::audio::Status;

const PERMISSION: &str = "allow your terminal app in System Settings > Privacy & Security > Microphone, then \
                          reopen the app";
const SILENT_SECONDS: usize = 5;

enum Message {
    Audio(Vec<i16>),
    Ended(String),
}

pub struct Microphone {
    device: Option<OsString>,
    running: Mutex<Running>,
}

struct Running {
    stream: Option<(Sender<Message>, Instant)>,
    stopped: bool,
}

impl Microphone {
    /// The rate is ignored: the microphone is read at its own rate, because changing it would disturb other apps.
    pub fn new(device: Option<OsString>, _rate: u32) -> Self {
        Self { device, running: Mutex::new(Running { stream: None, stopped: false }) }
    }

    /// Passes on audio (mono PCM16 and its rate) until the connection ends. `None` if the program is stopping.
    pub fn listen(&self, status: &Status, on_audio: impl FnMut(&[i16], u32)) -> Result<Option<Ended>, String> {
        let (messages, inbox) = channel();
        {
            let mut running = self.lock();
            if running.stopped {
                return Ok(None);
            }
            running.stream = Some((messages.clone(), Instant::now()));
        }
        let ended = match self.open(messages) {
            Ok((_stream, rate)) => receive(&inbox, rate, status, on_audio),
            Err(why) => Ended { why, heard: false },
        };
        let mut running = self.lock();
        running.stream = None;
        Ok((!running.stopped).then_some(ended))
    }

    pub fn stop(&self) {
        self.lock().stopped = true;
        self.end("the program is stopping");
    }

    /// After this, `listen` returns and can be called again.
    pub fn stop_if_stalled(&self, status: &Status) {
        let since = self.lock().stream.as_ref().map(|(_, since)| *since);
        if since.is_some_and(|since| status.is_stalled(since)) {
            self.end("the audio stream is stuck");
        }
    }

    fn end(&self, why: &str) {
        if let Some((messages, _)) = self.lock().stream.take() {
            let _ = messages.send(Message::Ended(why.into()));
        }
    }

    fn lock(&self) -> MutexGuard<'_, Running> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn open(&self, messages: Sender<Message>) -> Result<(Stream, u32), String> {
        let device = self.find()?;
        let supported = device.default_input_config().map_err(explain)?;
        let config = supported.config();
        let rate = config.sample_rate;
        if !(8_000..=192_000).contains(&rate) {
            return Err(format!("a sample rate of {rate} Hz is not supported, lower it in the Audio MIDI Setup app"));
        }
        let stream = match supported.sample_format() {
            SampleFormat::F32 => build::<f32>(&device, config, messages),
            SampleFormat::I16 => build::<i16>(&device, config, messages),
            other => return Err(format!("format {other} is not supported yet")),
        }
        .map_err(explain)?;
        stream.play().map_err(explain)?;
        Ok((stream, rate))
    }

    /// Searched again for every connection, because a USB microphone gets a new number after it is plugged in again.
    fn find(&self) -> Result<cpal::Device, String> {
        let host = cpal::default_host();
        let Some(wanted) = &self.device else {
            // Without any microphone, macOS returns an empty device that has no name.
            return host
                .default_input_device()
                .filter(|d| d.description().is_ok())
                .ok_or_else(|| "no microphone is connected".into());
        };
        host.input_devices()
            .map_err(explain)?
            .find(|d| d.description().is_ok_and(|d| *wanted == *d.name()))
            .ok_or_else(|| format!("{wanted:?} not found (list them with: naia-wake-cli devices)"))
    }
}

fn build<T>(device: &cpal::Device, config: StreamConfig, messages: Sender<Message>) -> Result<Stream, Error>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = usize::from(config.channels.max(1));
    let errors = messages.clone();
    let on_audio = move |data: &[T], _: &_| {
        let _ = messages.send(Message::Audio(data.chunks(channels).map(mono).collect()));
    };
    let on_error = move |e: Error| {
        // After anything except these three, the stream is dead and must be opened again.
        if !matches!(e.kind(), ErrorKind::Xrun | ErrorKind::DeviceChanged | ErrorKind::RealtimeDenied) {
            let _ = errors.send(Message::Ended(explain(e)));
        }
    };
    device.build_input_stream(config, on_audio, on_error, None)
}

/// Mean of all channels in one frame.
fn mono<T: Copy>(frame: &[T]) -> i16
where
    f32: FromSample<T>,
{
    i16::from_sample(frame.iter().map(|v| f32::from_sample_(*v)).sum::<f32>() / frame.len() as f32)
}

fn receive(inbox: &Receiver<Message>, rate: u32, status: &Status, mut on_audio: impl FnMut(&[i16], u32)) -> Ended {
    let mut heard = false;
    let mut zeros = Some(0); // zero samples since the start; `None` after the first sound or after the warning
    loop {
        let pcm = match inbox.recv() {
            Ok(Message::Audio(pcm)) => pcm,
            Ok(Message::Ended(why)) => return Ended { why, heard },
            Err(_) => return Ended { why: "the audio stream ended".into(), heard },
        };
        heard = true;
        status.received();
        on_audio(&pcm, rate);
        // Without permission, macOS does not always return an error; the audio just contains zeros.
        zeros = zeros.filter(|_| pcm.iter().all(|v| *v == 0)).map(|n| n + pcm.len());
        if zeros.is_some_and(|n| n >= SILENT_SECONDS * rate as usize) {
            eprintln!("microphone: complete silence for {SILENT_SECONDS} seconds. If this is unexpected, {PERMISSION}");
            zeros = None;
        }
    }
}

fn explain(error: Error) -> String {
    match error.kind() {
        ErrorKind::PermissionDenied => format!("microphone permission denied, {PERMISSION}"),
        _ => error.to_string(),
    }
}

pub fn devices() -> Result<Vec<Device>, String> {
    let host = cpal::default_host();
    let default = host.default_input_device();
    let device = |d: cpal::Device| {
        let name = d.description().ok()?.name().to_string();
        let description = if default.as_ref() == Some(&d) { "default" } else { "" };
        Some(Device { name, description: description.into() })
    };
    Ok(host.input_devices().map_err(explain)?.filter_map(device).collect())
}

/// cpal uses these two functions to record output audio, and macOS only has them since 14.2. This program only opens
/// microphones, so both are replaced with stubs. The system is not searched for them, and macOS 11 stays supported.
mod process_tap {
    const UNSUPPORTED: i32 = -1;

    #[no_mangle]
    extern "C" fn AudioHardwareCreateProcessTap() -> i32 {
        UNSUPPORTED
    }

    #[no_mangle]
    extern "C" fn AudioHardwareDestroyProcessTap() -> i32 {
        UNSUPPORTED
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channels_are_averaged() {
        assert_eq!(mono(&[0.5f32, 0.0]), 8_192);
        assert_eq!(mono(&[1_000i16, 2_000, 3_000]), 2_000);
        assert_eq!(mono(&[2.0f32]), i16::MAX);
        assert_eq!(mono(&[-2.0f32, -2.0]), i16::MIN);
    }

    #[test]
    fn stop_ends_the_stream() {
        let (messages, inbox) = channel();
        let microphone = Microphone::new(None, 16_000);
        microphone.lock().stream = Some((messages.clone(), Instant::now()));
        messages.send(Message::Audio(vec![1, 2, 3])).unwrap();
        microphone.stop();
        let (status, mut got) = (Status::new(), Vec::new());
        let ended = receive(&inbox, 48_000, &status, |pcm, rate| got.push((pcm.to_vec(), rate)));
        assert!(ended.heard && status.is_connected());
        assert_eq!(got, [(vec![1, 2, 3], 48_000)]);
        assert!(microphone.listen(&status, |_, _| panic!("already stopped")).unwrap().is_none());
    }
}
