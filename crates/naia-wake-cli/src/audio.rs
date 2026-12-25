//! State of the audio stream, and a PCM16 reader for stdin or `arecord`.
use std::io::{self, Read};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

/// A working microphone always sends audio, even during silence. No data for this long means it is stuck.
const STALL: Duration = Duration::from_secs(10);

/// State of the audio stream, for `GET /health` and for noticing a stuck microphone.
pub struct Status {
    start: Instant,
    connected: AtomicBool,
    last_ms: AtomicU64, // since `start`; 0 = no audio yet
}

impl Status {
    pub fn new() -> Self {
        Self { start: Instant::now(), connected: AtomicBool::new(false), last_ms: AtomicU64::new(0) }
    }

    pub fn received(&self) {
        self.last_ms.store((self.start.elapsed().as_millis() as u64).max(1), Relaxed);
        self.connected.store(true, Relaxed);
    }

    pub fn disconnected(&self) {
        self.connected.store(false, Relaxed);
    }

    pub fn is_connected(&self) -> bool {
        self.connected.load(Relaxed)
    }

    pub fn last_audio_age(&self) -> Option<Duration> {
        match self.last_ms.load(Relaxed) {
            0 => None,
            ms => Some(self.start.elapsed().saturating_sub(Duration::from_millis(ms))),
        }
    }

    /// `true` if a microphone running since `since` is stuck. This is also logged.
    pub fn is_stalled(&self, since: Instant) -> bool {
        let silent = self.last_audio_age().map_or(since.elapsed(), |age| age.min(since.elapsed()));
        if silent > STALL {
            eprintln!("microphone: no audio for {} seconds", silent.as_secs());
        }
        silent > STALL
    }
}

/// Reads little-endian PCM16 until the stream ends. Returns `true` if there was any audio.
pub fn read_pcm(mut input: impl Read, status: &Status, mut on_audio: impl FnMut(&[i16])) -> io::Result<bool> {
    let mut bytes = [0u8; 4096];
    let mut pcm = Vec::with_capacity(bytes.len() / 2);
    let mut kept = 0; // one byte left over when the pipe cuts a sample in half
    let mut any = false;
    loop {
        let n = match input.read(&mut bytes[kept..]) {
            Ok(0) => return Ok(any),
            Ok(n) => kept + n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        any = true;
        status.received();
        pcm.clear();
        pcm.extend(bytes[..n].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])));
        on_audio(&pcm);
        kept = n % 2;
        bytes[0] = bytes[n - 1];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A reader that returns `step` bytes at a time, like a pipe that cuts samples in half.
    struct Dribble<'a>(&'a [u8], usize);

    impl Read for Dribble<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = self.1.min(buf.len()).min(self.0.len());
            buf[..n].copy_from_slice(&self.0[..n]);
            self.0 = &self.0[n..];
            Ok(n)
        }
    }

    #[test]
    fn split_samples_are_joined() {
        let want: Vec<i16> = (0..9000).map(|i| (i * 7919 % 65_536 - 32_768) as i16).collect();
        let bytes: Vec<u8> = want.iter().flat_map(|v| v.to_le_bytes()).collect();
        for step in [1, 3, 4095, 4096, 100_000] {
            let mut got = Vec::new();
            assert!(read_pcm(Dribble(&bytes, step), &Status::new(), |pcm| got.extend_from_slice(pcm)).unwrap());
            assert!(got == want, "step {step}");
        }
    }

    #[test]
    fn empty_stream_is_not_audio() {
        let status = Status::new();
        assert!(!read_pcm(io::empty(), &status, |_| panic!("there is no audio")).unwrap());
        assert!(!status.is_connected() && status.last_audio_age().is_none());
    }
}
