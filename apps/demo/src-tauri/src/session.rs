//! One listening session. The microphone and the detector run on their own thread and tell the window through events.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample};
use naia_wake::{Config, Detector, Model, Sensitivity};
use serde::Serialize;
use tauri::{AppHandle, Emitter};

use crate::speech::{SpeechTracker, Utterance};

enum Message {
    Audio(Vec<f32>),
    Failed(String),
    Stop,
}

#[derive(Default)]
pub struct Session {
    sender: Mutex<Option<Sender<Message>>>,
    worker: Mutex<Option<JoinHandle<()>>>,
    log: Arc<AtomicBool>,
}

/// Payload of the "utterance" event.
#[derive(Clone, Serialize)]
struct UtteranceEvent {
    started_ms: i64,
    score: f32,
    detected: bool,
}

impl Session {
    /// Returns once the microphone is really on. A previous session is stopped first.
    pub fn start(&self, app: AppHandle, sensitivity: Sensitivity) -> Result<(), String> {
        let mut sender = self.sender.lock().map_err(|e| e.to_string())?;
        if let Some(old) = sender.take() {
            let _ = old.send(Message::Stop);
        }
        let mut worker = self.worker.lock().map_err(|e| e.to_string())?;
        if let Some(old) = worker.take() {
            let _ = old.join();
        }
        let (messages, inbox) = channel();
        let (ready, started) = channel();
        let microphone = messages.clone();
        let log = self.log.clone();
        *worker = Some(thread::spawn(move || {
            if let Err(e) = listen(&app, sensitivity, &log, microphone, &inbox, &ready) {
                let _ = ready.send(Err(e.clone()));
                let _ = app.emit("failed", e);
            }
        }));
        started.recv().map_err(|e| e.to_string())??;
        *sender = Some(messages);
        Ok(())
    }

    pub fn stop(&self) -> Result<(), String> {
        if let Some(sender) = self.sender.lock().map_err(|e| e.to_string())?.take() {
            let _ = sender.send(Message::Stop);
        }
        Ok(())
    }

    /// Waits for the thread, so that the microphone is released before the process exits.
    pub fn shutdown(&self) {
        let _ = self.stop();
        let worker = self.worker.lock().ok().and_then(|mut w| w.take());
        if let Some(worker) = worker {
            let _ = worker.join();
        }
    }

    pub fn set_log(&self, enabled: bool) {
        self.log.store(enabled, Ordering::Relaxed);
    }
}

/// Runs on its own thread, because cpal::Stream must not move between threads.
fn listen(
    app: &AppHandle,
    sensitivity: Sensitivity,
    log: &AtomicBool,
    microphone: Sender<Message>,
    inbox: &Receiver<Message>,
    ready: &Sender<Result<(), String>>,
) -> Result<(), String> {
    let mut detector = Detector::new(&Model::bundled(), Config::default().with_sensitivity(sensitivity));
    let device = cpal::default_host().default_input_device().ok_or("No microphone found")?;
    let supported = device.default_input_config().map_err(|e| e.to_string())?;
    let config = supported.config();
    let stream = match supported.sample_format() {
        SampleFormat::F32 => open_microphone::<f32>(&device, &config, microphone)?,
        SampleFormat::I16 => open_microphone::<i16>(&device, &config, microphone)?,
        SampleFormat::U16 => open_microphone::<u16>(&device, &config, microphone)?,
        other => return Err(format!("Unsupported microphone format: {other:?}")),
    };
    stream.play().map_err(|e| e.to_string())?;
    let _ = ready.send(Ok(()));
    let rate = config.sample_rate.0;
    let mut speech = SpeechTracker::new();
    let result = loop {
        match inbox.recv() {
            Ok(Message::Audio(x)) => {
                let rms = (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt();
                let _ = app.emit("level", rms);
                let hits = match detector.push(&x, rate) {
                    Ok(hits) => hits,
                    Err(e) => break Err(format!("The detector stopped: {e}")),
                };
                for _ in &hits {
                    let _ = app.emit("wake", ());
                }
                let duration = Duration::from_secs_f64(x.len() as f64 / f64::from(rate));
                let done = speech.push(rms, duration, detector.take_peak(), !hits.is_empty());
                emit_utterance(app, log, done);
            }
            Ok(Message::Failed(e)) => break Err(e),
            Ok(Message::Stop) | Err(_) => break Ok(()),
        }
    };
    emit_utterance(app, log, speech.finish());
    result
}

fn open_microphone<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    messages: Sender<Message>,
) -> Result<cpal::Stream, String>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = config.channels.max(1) as usize;
    let errors = messages.clone();
    let on_audio = move |data: &[T], _: &_| {
        let mono = |frame: &[T]| frame.iter().map(|s| f32::from_sample(*s)).sum::<f32>() / frame.len() as f32;
        let _ = messages.send(Message::Audio(data.chunks(channels).map(mono).collect()));
    };
    let on_error = move |e: cpal::StreamError| {
        let _ = errors.send(Message::Failed(e.to_string()));
    };
    device.build_input_stream(config, on_audio, on_error, None).map_err(|e| e.to_string())
}

fn emit_utterance(app: &AppHandle, log: &AtomicBool, utterance: Option<Utterance>) {
    let Some(u) = utterance.filter(|_| log.load(Ordering::Relaxed)) else { return };
    let started = SystemTime::now() - u.age;
    let started_ms = started.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
    let _ = app.emit("utterance", UtteranceEvent { started_ms, score: u.score, detected: u.detected });
}
