use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

#[path = "src/timestamp.rs"]
mod timestamp;

fn main() {
    // This file does not exist on purpose: the script then always runs again, so the commit and date are never stale.
    println!("cargo:rerun-if-changed=always-rerun");
    println!("cargo:rustc-env=NAIA_BUILD_COMMIT={}", commit());
    println!("cargo:rustc-env=NAIA_BUILD_DATE={}", date());
    tauri_build::build()
}

/// From git, or from `NAIA_BUILD_COMMIT` when building without git.
fn commit() -> String {
    let output = Command::new("git").args(["rev-parse", "--short", "HEAD"]).output();
    let git = output.ok().filter(|o| o.status.success()).and_then(|o| String::from_utf8(o.stdout).ok());
    let commit = git.or_else(|| std::env::var("NAIA_BUILD_COMMIT").ok()).unwrap_or_default();
    match commit.trim() {
        "" => "no-git".into(),
        commit => commit.into(),
    }
}

/// Today's date in UTC, `YYYY-MM-DD`.
fn date() -> String {
    let seconds = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let day = timestamp::timestamp(seconds);
    format!("{}-{}-{}", &day[..4], &day[4..6], &day[6..8])
}
