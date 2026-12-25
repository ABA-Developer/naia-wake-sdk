//! Detected wake phrases, written as JSON to stdout and the webhook.
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::Sender;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::outbox::Outbox;

#[derive(Clone, Copy)]
pub enum Source {
    Voice { score: f32 },
    Api,
}

/// Destination of every wake event, from voice and from the API: stdout and the webhook.
pub struct Events {
    pub count: AtomicU64,
    stdout: Outbox,
    webhook: Option<Outbox>,
}

impl Events {
    /// `stop` is notified if the reader of stdout closes it.
    pub fn new(webhook: Option<Outbox>, stop: Sender<Result<(), String>>) -> Self {
        let stdout = Outbox::start("stdout", move |json| {
            let mut out = std::io::stdout().lock();
            if writeln!(out, "{json}").and_then(|()| out.flush()).is_err() {
                let _ = stop.send(Err("stdout was closed by its reader".into()));
            }
        });
        Self { count: AtomicU64::new(0), stdout, webhook }
    }

    pub fn wake(&self, source: Source) {
        let json = wake_json(source, SystemTime::now());
        self.count.fetch_add(1, Relaxed);
        if let Some(webhook) = &self.webhook {
            webhook.send(json.clone());
        }
        self.stdout.send(json);
    }

    /// Sends the rest of the queue, until `deadline` at the latest.
    pub fn finish(&self, deadline: Instant) {
        self.stdout.finish(deadline);
        if let Some(webhook) = &self.webhook {
            webhook.finish(deadline);
        }
    }
}

fn wake_json(source: Source, time: SystemTime) -> String {
    let time = utc(time);
    match source {
        Source::Voice { score } => {
            format!(r#"{{"event":"wake","source":"voice","time":"{time}","score":{score:.2}}}"#)
        }
        Source::Api => format!(r#"{{"event":"wake","source":"api","time":"{time}"}}"#),
    }
}

/// RFC 3339 in UTC, with milliseconds.
fn utc(time: SystemTime) -> String {
    let ms = time.duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64;
    let (days, ms) = (ms / 86_400_000, ms % 86_400_000);
    // Years start on 1 March so that the leap day comes last (the civil_from_days algorithm by Howard Hinnant).
    let z = days + 719_468;
    let (era, day_of_era) = (z / 146_097, z % 146_097);
    let year_of_era = (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 { shifted_month + 3 } else { shifted_month - 9 };
    let year = era * 400 + year_of_era + u64::from(month <= 2);
    let (h, m, s) = (ms / 3_600_000, ms / 60_000 % 60, ms / 1_000 % 60);
    format!("{year:04}-{month:02}-{day:02}T{h:02}:{m:02}:{s:02}.{:03}Z", ms % 1_000)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn at(ms: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_millis(ms)
    }

    /// The seconds come from `date -u -d ... +%s`.
    #[test]
    fn utc_time() {
        for (ms, want) in [
            (0, "1970-01-01T00:00:00.000Z"),
            (951_782_399_999, "2000-02-28T23:59:59.999Z"),
            (951_782_400_000, "2000-02-29T00:00:00.000Z"),
            (1_709_251_199_000, "2024-02-29T23:59:59.000Z"),
            (1_735_689_599_000, "2024-12-31T23:59:59.000Z"),
            (1_798_081_200_123, "2026-12-24T03:00:00.123Z"),
            (4_107_542_400_000, "2100-03-01T00:00:00.000Z"),
        ] {
            assert_eq!(utc(at(ms)), want);
        }
    }

    #[test]
    fn json_shape() {
        let time = at(1_798_081_200_123);
        assert_eq!(
            wake_json(Source::Voice { score: 0.9786 }, time),
            r#"{"event":"wake","source":"voice","time":"2026-12-24T03:00:00.123Z","score":0.98}"#
        );
        assert_eq!(
            wake_json(Source::Api, time),
            r#"{"event":"wake","source":"api","time":"2026-12-24T03:00:00.123Z"}"#
        );
    }
}
