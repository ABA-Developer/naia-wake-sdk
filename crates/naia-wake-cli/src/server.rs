//! Small HTTP API: `POST /wake` and `GET /health`.
use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use subtle::ConstantTimeEq;

use crate::audio::Status;
use crate::event::{Events, Source};

const MAX_CONNECTIONS: usize = 32;
/// For the whole connection, not per `read`, so that clients that trickle data are also cut off.
const DEADLINE: Duration = Duration::from_secs(5);
const MAX_HEAD: usize = 8 * 1024;
const MAX_DISCARD: u64 = 64 * 1024;

/// HTTP status line and JSON body.
type Answer = (&'static str, String);

/// Trigger API: `POST /wake` and `GET /health`.
pub struct Api {
    pub token: Option<String>,
    pub status: Arc<Status>,
    pub events: Arc<Events>,
}

impl Api {
    pub fn start(self, address: &str) -> Result<(), String> {
        let addresses: Vec<SocketAddr> = address
            .to_socket_addrs()
            .map_err(|e| format!("invalid --http address: {address} ({e}). Example: 127.0.0.1:8765"))?
            .collect();
        if self.token.is_none() && !addresses.iter().all(|a| a.ip().is_loopback()) {
            return Err(format!(
                "--http {address} can be reached from the network, so NAIA_HTTP_TOKEN must be set. \
                 Without a token, use 127.0.0.1"
            ));
        }
        let failed = |e| format!("cannot open --http {address}: {e}");
        let listener = TcpListener::bind(&addresses[..]).map_err(failed)?;
        eprintln!("API: http://{}", listener.local_addr().map_err(failed)?);
        thread::spawn(move || Arc::new(self).accept(&listener));
        Ok(())
    }

    fn accept(self: Arc<Self>, listener: &TcpListener) {
        let slots = Arc::new(()); // each connection holds one copy until its thread ends
        let mut failing = false;
        loop {
            let result = listener.accept().and_then(|(socket, _)| {
                if Arc::strong_count(&slots) > MAX_CONNECTIONS {
                    refuse(socket);
                    return Ok(());
                }
                let (api, slot) = (self.clone(), slots.clone());
                let serve = move || {
                    let _ = api.serve(socket); // an error here means the client left or ran out of time
                    drop(slot);
                };
                thread::Builder::new().spawn(serve).map(drop)
            });
            if let Err(e) = &result {
                if !failing {
                    eprintln!("API: cannot accept a connection: {e}");
                }
                thread::sleep(Duration::from_millis(100));
            }
            failing = result.is_err();
        }
    }

    fn serve(&self, socket: TcpStream) -> io::Result<()> {
        let mut client = Client { socket, deadline: Instant::now() + DEADLINE };
        let mut head = [0; MAX_HEAD];
        let mut len = 0;
        let answer = loop {
            if let Some(answer) = self.answer(&head[..len]) {
                break answer;
            }
            if len == MAX_HEAD {
                break error("431 Request Header Fields Too Large", "headers too large");
            }
            match client.read(&mut head[len..])? {
                0 => break error("400 Bad Request", "incomplete request"),
                n => len += n,
            }
        };
        // Short answers always fit in the kernel buffer, so writing them does not wait for the client.
        reply(&mut client.socket, &answer)?;
        // Closing a socket while data is still arriving makes the client see a reset before it reads the answer.
        io::copy(&mut client.take(MAX_DISCARD), &mut io::sink())?;
        Ok(())
    }

    /// `None` if the headers are not complete yet.
    fn answer(&self, head: &[u8]) -> Option<Answer> {
        let mut headers = [httparse::EMPTY_HEADER; 64];
        let mut request = httparse::Request::new(&mut headers);
        match request.parse(head) {
            Ok(httparse::Status::Complete(_)) => {}
            Ok(httparse::Status::Partial) => return None,
            Err(_) => return Some(error("400 Bad Request", "not an HTTP request")),
        }
        let path = request.path.unwrap_or_default().split('?').next().unwrap_or_default();
        Some(match (request.method.unwrap_or_default(), path) {
            ("POST", "/wake") => {
                let header =
                    |name: &str| request.headers.iter().find(|h| h.name.eq_ignore_ascii_case(name)).map(|h| h.value);
                // Without a token, any web page opened on this device could send a POST to loopback.
                if self.token.is_none() && header("Origin").is_some() {
                    return Some(error("403 Forbidden", "requests from browsers are rejected"));
                }
                if !token_matches(self.token.as_deref(), header("Authorization")) {
                    return Some(error("401 Unauthorized", "wrong token"));
                }
                self.events.wake(Source::Api);
                ("200 OK", r#"{"ok":true}"#.into())
            }
            ("GET", "/health") => ("200 OK", self.health()),
            (_, "/wake" | "/health") => error("405 Method Not Allowed", "wrong method"),
            _ => error("404 Not Found", "not found"),
        })
    }

    fn health(&self) -> String {
        let microphone = if self.status.is_connected() { "connected" } else { "disconnected" };
        let age = self.status.last_audio_age().map_or("null".into(), |age| age.as_millis().to_string());
        let wakes = self.events.count.load(Relaxed);
        format!(r#"{{"microphone":"{microphone}","last_audio_age_ms":{age},"wakes":{wakes}}}"#)
    }
}

struct Client {
    socket: TcpStream,
    deadline: Instant,
}

impl Read for Client {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.socket.set_read_timeout(Some(left))?;
        self.socket.read(buf)
    }
}

/// Runs on the accept thread, so it must not wait for the client.
fn refuse(mut socket: TcpStream) {
    if socket.set_nonblocking(true).is_ok() {
        let _ = reply(&mut socket, &error("503 Service Unavailable", "too many connections"));
        let _ = socket.read(&mut [0; MAX_HEAD]);
    }
}

fn reply(socket: &mut TcpStream, (status, body): &Answer) -> io::Result<()> {
    let fields = format!("Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close", body.len());
    socket.write_all(format!("HTTP/1.1 {status}\r\n{fields}\r\n\r\n{body}").as_bytes())?;
    socket.shutdown(Shutdown::Write)
}

fn error(status: &'static str, why: &str) -> Answer {
    (status, format!(r#"{{"error":"{why}"}}"#))
}

fn token_matches(token: Option<&str>, header: Option<&[u8]>) -> bool {
    let Some(token) = token else { return true };
    let given = header.and_then(|h| h.strip_prefix(b"Bearer ")).unwrap_or_default();
    given.ct_eq(token.as_bytes()).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token() {
        let check = |header: Option<&str>| token_matches(Some("secret"), header.map(str::as_bytes));
        assert!(check(Some("Bearer secret")));
        for wrong in ["Bearer secreu", "Bearer secre", "Bearer secret2", "Bearer ", "secret", "Basic secret", ""] {
            assert!(!check(Some(wrong)), "{wrong}");
        }
        assert!(!check(None));
        assert!(token_matches(None, None));
    }
}
