//! CPU and RAM use of this process (the WebKit process of the window is not counted).
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter};

/// Payload of the "usage" event.
#[derive(Clone, Serialize)]
struct Usage {
    cpu_percent: f64,
    ram_mb: f64,
}

/// Sends a "usage" event every 2 seconds.
pub fn watch(app: AppHandle) {
    thread::spawn(move || loop {
        let (cpu, start) = (cpu_seconds(), Instant::now());
        thread::sleep(Duration::from_secs(2));
        let cpu_percent = (cpu_seconds() - cpu) / start.elapsed().as_secs_f64() * 100.0;
        let _ = app.emit("usage", Usage { cpu_percent, ram_mb: ram_mb() });
    });
}

/// Total CPU seconds (user + system) of this process.
fn cpu_seconds() -> f64 {
    // SAFETY: `rusage` is a plain C struct; getrusage only fills it.
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    if unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) } != 0 {
        return 0.0;
    }
    let seconds = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 / 1e6;
    seconds(usage.ru_utime) + seconds(usage.ru_stime)
}

/// Resident memory of this process in MB.
fn ram_mb() -> f64 {
    let size = size_of::<libc::proc_taskinfo>() as libc::c_int;
    // SAFETY: `info` is `size` bytes long and is only read when it was filled completely.
    let mut info: libc::proc_taskinfo = unsafe { std::mem::zeroed() };
    let filled = unsafe { libc::proc_pidinfo(libc::getpid(), libc::PROC_PIDTASKINFO, 0, (&raw mut info).cast(), size) };
    if filled == size {
        info.pti_resident_size as f64 / 1_048_576.0
    } else {
        0.0
    }
}
