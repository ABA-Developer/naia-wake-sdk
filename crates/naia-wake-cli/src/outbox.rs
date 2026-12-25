//! Delivery queues for stdout and the webhook.
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

const CAPACITY: usize = 32;

/// A bounded queue with its own thread, so that detection and the API never wait for the receiver.
pub struct Outbox {
    name: &'static str,
    queue: SyncSender<String>,
    pending: Arc<AtomicUsize>,
}

impl Outbox {
    pub fn start(name: &'static str, mut deliver: impl FnMut(String) + Send + 'static) -> Self {
        let (queue, jobs) = sync_channel(CAPACITY);
        let pending = Arc::new(AtomicUsize::new(0));
        let left = pending.clone();
        thread::spawn(move || {
            for json in jobs {
                deliver(json);
                left.fetch_sub(1, SeqCst);
            }
        });
        Self { name, queue, pending }
    }

    pub fn send(&self, json: String) {
        self.pending.fetch_add(1, SeqCst);
        if self.queue.try_send(json).is_err() {
            self.pending.fetch_sub(1, SeqCst);
            eprintln!("{}: queue full, one wake event was not sent", self.name);
        }
    }

    /// Waits for the queue to empty, until `deadline` at the latest.
    pub fn finish(&self, deadline: Instant) {
        while self.pending.load(SeqCst) > 0 {
            if Instant::now() >= deadline {
                eprintln!("{}: {} wake events were not sent before stopping", self.name, self.pending.load(SeqCst));
                return;
            }
            thread::sleep(Duration::from_millis(5));
        }
    }
}
