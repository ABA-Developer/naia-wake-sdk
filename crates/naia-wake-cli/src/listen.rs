//! The `listen` command: connects the microphone, detector, webhook, and API until the program is stopped.
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use naia_wake::{Detector, Model};
use signal_hook::consts::{SIGINT, SIGTERM};
use signal_hook::iterator::Signals;

use crate::args::Listen;
use crate::audio::{read_pcm, Status};
use crate::event::{Events, Source};
use crate::microphone::Microphone;
use crate::server::Api;
use crate::webhook;

const MAX_RETRY: Duration = Duration::from_secs(10);
/// Time to send the remaining wake events when stopping. Must be below TimeoutStopSec in the systemd unit.
const DRAIN: Duration = Duration::from_secs(5);

pub fn run(options: Listen) -> Result<(), String> {
    let (stop, stopped) = channel();
    let mut signals = Signals::new([SIGINT, SIGTERM]).map_err(|e| format!("cannot install the signal handler: {e}"))?;
    let on_signal = stop.clone();
    thread::spawn(move || signals.forever().for_each(|_| drop(on_signal.send(Ok(())))));

    let webhook = options.webhook.map(|url| webhook::start(&url, secret("NAIA_WEBHOOK_TOKEN"))).transpose()?;
    let events = Arc::new(Events::new(webhook, stop.clone()));
    let status = Arc::new(Status::new());
    if let Some(address) = &options.http {
        Api { token: secret("NAIA_HTTP_TOKEN"), status: status.clone(), events: events.clone() }.start(address)?;
    }

    let microphone = (!options.stdin).then(|| Arc::new(Microphone::new(options.device, options.rate)));
    let mut listener = Listener {
        detector: Detector::new(&Model::bundled(), options.config),
        status: status.clone(),
        events: events.clone(),
    };
    let source = microphone.clone();
    thread::spawn(move || {
        let work = AssertUnwindSafe(|| match source {
            Some(microphone) => listener.microphone(&microphone),
            None => listener.stdin(options.rate),
        });
        let result =
            catch_unwind(work).unwrap_or_else(|_| Err("detection stopped because of a bug in the program".into()));
        let _ = stop.send(result);
    });

    let result = loop {
        match stopped.recv_timeout(Duration::from_secs(1)) {
            Ok(result) => break result,
            Err(RecvTimeoutError::Disconnected) => break Ok(()),
            Err(RecvTimeoutError::Timeout) => {
                if let Some(microphone) = &microphone {
                    microphone.stop_if_stalled(&status);
                }
            }
        }
    };
    if let Some(microphone) = &microphone {
        microphone.stop();
    }
    events.finish(Instant::now() + DRAIN);
    result
}

/// An empty line in an EnvironmentFile (`NAIA_HTTP_TOKEN=`) counts as not set.
fn secret(name: &str) -> Option<String> {
    // Lossy, not `var().ok()`: a token that is not UTF-8 must not count as empty, because that would open the API.
    std::env::var_os(name).map(|v| v.to_string_lossy().into_owned()).filter(|v| !v.is_empty())
}

struct Listener {
    detector: Detector,
    status: Arc<Status>,
    events: Arc<Events>,
}

impl Listener {
    fn stdin(&mut self, rate: u32) -> Result<(), String> {
        let status = self.status.clone();
        let result = read_pcm(std::io::stdin().lock(), &status, |pcm| self.detect(pcm, rate));
        status.disconnected();
        result.map(drop).map_err(|e| format!("cannot read stdin: {e}"))
    }

    fn microphone(&mut self, microphone: &Microphone) -> Result<(), String> {
        let status = self.status.clone();
        let mut retry = Duration::from_secs(1);
        while let Some(ended) = microphone.listen(&status, |pcm, rate| self.detect(pcm, rate))? {
            status.disconnected();
            if ended.heard {
                retry = Duration::from_secs(1);
            }
            eprintln!("microphone: {}, trying again in {} s", ended.why, retry.as_secs());
            thread::sleep(retry);
            retry = (retry * 2).min(MAX_RETRY);
            self.detector.reset();
        }
        Ok(())
    }

    fn detect(&mut self, pcm: &[i16], rate: u32) {
        // The rate was checked earlier and PCM16 is always in range, so this cannot fail.
        for hit in self.detector.push_i16(pcm, rate).expect("valid audio") {
            self.events.wake(Source::Voice { score: hit.score });
        }
    }
}
