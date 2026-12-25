//! Sends wake events to a webhook with POST, and retries after a failure.
use std::thread;
use std::time::Duration;

use ureq::http::Uri;
use ureq::Agent;

use crate::outbox::Outbox;

const TIMEOUT: Duration = Duration::from_secs(10);
const ATTEMPTS: u32 = 3;

/// A queue that sends every wake event to `url` with POST.
pub fn start(url: &str, token: Option<String>) -> Result<Outbox, String> {
    let uri: Uri = url.parse().map_err(|_| format!("invalid webhook address: {url}"))?;
    if !matches!(uri.scheme_str(), Some("http" | "https")) {
        return Err(format!("the webhook address must start with http:// or https://: {url}"));
    }
    // Deprecated only because it lacks post-quantum cryptography; its replacement is hard to cross-compile to ARM.
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let _ = provider.install_default(); // only fails if one is already installed
    let agent: Agent = Agent::config_builder()
        .timeout_global(Some(TIMEOUT))
        .http_status_as_error(false)
        // A 301/302 redirect turns POST into GET, so the wake event would be lost without a sign.
        .max_redirects(0)
        .build()
        .into();
    let post = move |json: &str| {
        let mut request = agent.post(&uri).header("Content-Type", "application/json");
        if let Some(token) = &token {
            request = request.header("Authorization", format!("Bearer {token}"));
        }
        let status = request.send(json).map_err(|e| e.to_string())?.status();
        if status.is_success() {
            Ok(())
        } else {
            Err(format!("the server answered HTTP {}", status.as_u16()))
        }
    };
    Ok(Outbox::start("webhook", move |json| {
        for attempt in 1..=ATTEMPTS {
            match post(&json) {
                Ok(()) => return,
                Err(why) => eprintln!("webhook: attempt {attempt} of {ATTEMPTS} failed: {why}"),
            }
            if attempt < ATTEMPTS {
                thread::sleep(Duration::from_secs(attempt.into()));
            }
        }
    }))
}
