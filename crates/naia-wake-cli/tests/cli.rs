//! Runs the real `naia-wake-cli`: audio through stdin or a fake `arecord`, network through a local server.
#![cfg(unix)]
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::thread;
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_naia-wake-cli");
const LONG: Duration = Duration::from_secs(40);

/// 40 clips, sorted by voice. Those in the `wake` folder must trigger once, those in `other` must not trigger.
fn clips() -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/clips");
    let files = |folder| fs::read_dir(dir.join(folder)).unwrap().map(|f| f.unwrap().path());
    let mut clips: Vec<_> = files("wake").chain(files("other")).collect();
    clips.sort_by_key(|p| {
        let name = p.file_stem().unwrap().to_string_lossy();
        name.rsplit_once('_').map(|(text, voice)| (voice.to_string(), text.to_string()))
    });
    assert_eq!(clips.len(), 40);
    clips
}

fn is_wake(path: &Path) -> bool {
    path.parent().unwrap().ends_with("wake")
}

/// Joins the clips into PCM16: half a second of silence first, and 1.6 seconds after every clip.
fn stream(clips: &[PathBuf]) -> (u32, Vec<u8>) {
    let rate = hound::WavReader::open(&clips[0]).unwrap().spec().sample_rate;
    let mut pcm = vec![0i16; rate as usize / 2];
    for clip in clips {
        let mut wav = hound::WavReader::open(clip).unwrap();
        assert_eq!(wav.spec().sample_rate, rate);
        pcm.extend(wav.samples::<i16>().map(Result::unwrap));
        pcm.resize(pcm.len() + rate as usize * 8 / 5, 0);
    }
    (rate, pcm.iter().flat_map(|v| v.to_le_bytes()).collect())
}

fn one_wake() -> (u32, Vec<u8>) {
    let clip = clips().into_iter().find(|c| is_wake(c)).unwrap();
    stream(&[clip])
}

fn folder(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

struct Running {
    child: Child,
    stdin: Option<ChildStdin>,
    out: Receiver<String>,
    err: Receiver<String>,
}

fn lines(input: impl Read + Send + 'static) -> Receiver<String> {
    let (send, lines) = channel();
    thread::spawn(move || BufReader::new(input).lines().map_while(Result::ok).try_for_each(|l| send.send(l)));
    lines
}

impl Running {
    fn start(command: &mut Command) -> Self {
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        let (out, err) = (lines(child.stdout.take().unwrap()), lines(child.stderr.take().unwrap()));
        Self { stdin: child.stdin.take(), child, out, err }
    }

    fn feed(&mut self, pcm: &[u8]) {
        self.stdin.as_mut().unwrap().write_all(pcm).unwrap();
    }

    fn event(&self) -> String {
        self.out.recv_timeout(LONG).expect("no event")
    }

    fn log(&self, part: &str) -> String {
        let deadline = Instant::now() + LONG;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let line = self.err.recv_timeout(left).unwrap_or_else(|_| panic!("no log line: {part}"));
            if line.contains(part) {
                return line;
            }
        }
    }

    fn api(&self) -> String {
        self.log("API: ").trim_start_matches("API: http://").to_string()
    }

    fn terminate(&mut self) -> ExitStatus {
        assert!(Command::new("kill").arg(self.child.id().to_string()).status().unwrap().success());
        self.exit()
    }

    fn exit(&mut self) -> ExitStatus {
        let deadline = Instant::now() + LONG;
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status;
            }
            assert!(Instant::now() < deadline, "the program did not stop");
            thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn listen(rate: u32, extra: &[&str]) -> Command {
    let mut command = Command::new(BIN);
    command.args(["listen", "--rate", &rate.to_string()]).args(extra);
    command.env_remove("NAIA_HTTP_TOKEN").env_remove("NAIA_WEBHOOK_TOKEN");
    command
}

fn assert_voice(event: &str) {
    let rest = event.strip_prefix(r#"{"event":"wake","source":"voice","time":"20"#).expect(event);
    let (time, score) = rest.split_once(r#"Z","score":"#).expect(event);
    assert_eq!(time.len(), "26-12-24T03:00:00.123".len(), "{event}");
    let score: f32 = score.strip_suffix('}').expect(event).parse().expect(event);
    assert!((0.5..=1.0).contains(&score), "{event}");
}

// ---- wav ----

#[test]
fn wav_checks_every_clip() {
    let clips = clips();
    let output = Command::new(BIN).arg("wav").args(&clips).output().unwrap();
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    assert_eq!(text.lines().count(), 40);
    for (line, clip) in text.lines().zip(&clips) {
        let result = line.strip_prefix(&format!("{}: ", clip.display())).expect(line);
        let (times, score) = result.split_once(", highest score ").expect(line);
        assert!((0.0..=1.0).contains(&score.parse::<f32>().unwrap()), "{line}");
        if is_wake(clip) {
            assert!(times.strip_suffix('s').expect(line).parse::<f32>().expect(line) > 0.0, "{line}");
        } else {
            assert_eq!(times, "no wake phrase", "{line}");
        }
    }
}

/// Sound only in the left channel, twice as loud: the mean is exactly the original clip.
#[test]
fn wav_stereo_float_is_averaged() {
    let dir = folder("stereo");
    let clip = clips().into_iter().find(|c| is_wake(c)).unwrap();
    let mut mono = hound::WavReader::open(&clip).unwrap();
    let spec =
        hound::WavSpec { channels: 2, bits_per_sample: 32, sample_format: hound::SampleFormat::Float, ..mono.spec() };
    let stereo = dir.join("stereo.wav");
    let mut writer = hound::WavWriter::create(&stereo, spec).unwrap();
    for v in mono.samples::<i16>() {
        writer.write_sample(f32::from(v.unwrap()) / 16_384.0).unwrap();
        writer.write_sample(0.0f32).unwrap();
    }
    writer.finalize().unwrap();
    let run = |path: &Path| {
        let output = Command::new(BIN).arg("wav").arg(path).output().unwrap();
        let text = String::from_utf8(output.stdout).unwrap();
        text.split_once(".wav: ").expect(&text).1.to_string()
    };
    assert_eq!(run(&stereo), run(&clip));
}

#[test]
fn wav_bad_file_does_not_stop_the_rest() {
    let bad = folder("bad").join("bad.wav");
    fs::write(&bad, "not a wav file").unwrap();
    let output = Command::new(BIN).arg("wav").arg(&bad).arg(&clips()[0]).output().unwrap();
    assert!(!output.status.success());
    assert_eq!(String::from_utf8(output.stdout).unwrap().lines().count(), 1);
    assert!(String::from_utf8(output.stderr).unwrap().contains("1 of 2 files"));
}

// ---- listen --stdin ----

#[test]
fn stdin_stream_gives_sixteen_events() {
    let (rate, pcm) = stream(&clips());
    let mut p = Running::start(&mut listen(rate, &["--stdin"]));
    p.feed(&pcm);
    p.stdin = None;
    assert!(p.exit().success());
    let events: Vec<_> = p.out.iter().collect();
    assert_eq!(events.len(), 16, "{events:#?}");
    events.iter().for_each(|e| assert_voice(e));
}

// ---- webhook ----

struct Hook {
    url: String,
    /// (Authorization, body)
    posts: Receiver<(String, String)>,
}

/// Fake server: answers request n with `answer(n)` = (delay, status), one at a time.
fn hook(answer: impl Fn(usize) -> (Duration, u16) + Send + 'static) -> Hook {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/naia", server.local_addr().unwrap());
    let (send, posts) = channel();
    thread::spawn(move || {
        for (n, socket) in server.incoming().enumerate() {
            let mut socket = BufReader::new(socket.unwrap());
            let mut line = String::new();
            socket.read_line(&mut line).unwrap();
            assert_eq!(line, "POST /naia HTTP/1.1\r\n");
            let mut headers = std::collections::HashMap::new();
            loop {
                line.clear();
                socket.read_line(&mut line).unwrap();
                let Some((name, value)) = line.trim_end().split_once(": ") else { break };
                headers.insert(name.to_lowercase(), value.to_string());
            }
            assert_eq!(headers["content-type"], "application/json");
            let mut body = vec![0; headers["content-length"].parse().unwrap()];
            socket.read_exact(&mut body).unwrap();
            let (delay, status) = answer(n);
            // Only requests that arrived are recorded; the answer may be late.
            let token = headers.remove("authorization").unwrap_or_default();
            if send.send((token, String::from_utf8(body).unwrap())).is_err() {
                return;
            }
            thread::sleep(delay);
            let _ = write!(socket.get_mut(), "HTTP/1.1 {status} X\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        }
    });
    Hook { url, posts }
}

#[test]
fn webhook_retries_until_accepted() {
    let hook = hook(|n| (Duration::ZERO, if n < 2 { 503 } else { 204 }));
    let (rate, pcm) = one_wake();
    let mut p = Running::start(listen(rate, &["--stdin", "--webhook", &hook.url]).env("NAIA_WEBHOOK_TOKEN", "secret"));
    p.feed(&pcm);
    p.stdin = None;
    let event = p.event();
    for _ in 0..3 {
        assert_eq!(hook.posts.recv_timeout(LONG).unwrap(), ("Bearer secret".to_string(), event.clone()));
    }
    assert!(p.exit().success());
    assert!(hook.posts.try_recv().is_err(), "sent again after it was accepted");
    let log: Vec<_> = p.err.iter().collect();
    assert_eq!(log.len(), 2, "{log:?}");
    assert!(log.iter().all(|l| l.contains("503") && !l.contains("secret")), "{log:?}");
}

/// The server holds the first request past the 10 second limit. Detection keeps running, and no wake event is lost.
#[test]
fn slow_webhook_does_not_block_detection() {
    let hold = Duration::from_secs(12);
    let hook = hook(move |n| (if n == 0 { hold } else { Duration::ZERO }, 200));
    // Only four clips, so that the 8 second limit below stays generous on a busy machine.
    let (rate, pcm) = stream(&clips().into_iter().filter(|c| is_wake(c)).take(4).collect::<Vec<_>>());
    let mut p = Running::start(&mut listen(rate, &["--stdin", "--webhook", &hook.url]));
    // One wake phrase comes first, so that the server is already holding a request when the next ones arrive.
    p.feed(&one_wake().1);
    let first = p.event();
    let (token, body) = hook.posts.recv_timeout(LONG).unwrap();
    assert_eq!((token.as_str(), &body), ("", &first));
    let held = Instant::now();
    p.feed(&pcm);
    let events: Vec<_> = (0..4).map(|_| p.event()).collect();
    assert!(held.elapsed() < Duration::from_secs(8), "detection waited for the webhook: {:?}", held.elapsed());

    p.log("attempt 1 of 3 failed");
    let sent: Vec<_> = (0..5).map(|_| hook.posts.recv_timeout(LONG).unwrap().1).collect();
    assert_eq!(sent[0], first);
    assert_eq!(sent[1..], events);
}

#[test]
fn sigterm_waits_for_webhook() {
    let hook = hook(|n| (Duration::from_secs(if n == 0 { 2 } else { 0 }), if n == 0 { 503 } else { 200 }));
    let (rate, pcm) = one_wake();
    let mut p = Running::start(&mut listen(rate, &["--stdin", "--webhook", &hook.url]));
    p.feed(&pcm);
    let event = p.event();
    hook.posts.recv_timeout(LONG).unwrap();
    assert!(p.terminate().success());
    assert_eq!(hook.posts.try_recv().expect("there was no second attempt").1, event);
}

// ---- API ----

/// Sends raw bytes and returns the answer until the connection is closed.
fn raw(address: &str, request: &str) -> String {
    let mut socket = TcpStream::connect(address).unwrap();
    socket.set_read_timeout(Some(LONG)).unwrap();
    socket.write_all(request.as_bytes()).unwrap();
    let mut answer = String::new();
    socket.read_to_string(&mut answer).unwrap();
    answer
}

fn call(address: &str, line: &str, headers: &str) -> (u16, String) {
    let answer = raw(address, &format!("{line} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n{headers}\r\n"));
    let status = answer.split(' ').nth(1).expect(&answer).parse().unwrap();
    (status, answer.split_once("\r\n\r\n").unwrap().1.to_string())
}

#[test]
fn api_without_token_on_loopback() {
    let (rate, pcm) = one_wake();
    let mut p = Running::start(&mut listen(rate, &["--stdin", "--http", "127.0.0.1:0"]));
    let api = p.api();
    assert_eq!(
        call(&api, "GET /health", ""),
        (200, r#"{"microphone":"disconnected","last_audio_age_ms":null,"wakes":0}"#.into())
    );

    assert_eq!(call(&api, "POST /wake", "").0, 200);
    let event = p.event();
    assert!(event.starts_with(r#"{"event":"wake","source":"api","time":"20"#), "{event}");
    assert!(event.ends_with(r#"Z"}"#), "{event}");

    p.feed(&pcm);
    assert_voice(&p.event());
    let health = call(&api, "GET /health", "").1;
    let age = health.strip_prefix(r#"{"microphone":"connected","last_audio_age_ms":"#).expect(&health);
    let age: u64 = age.strip_suffix(r#","wakes":2}"#).expect(&health).parse().unwrap();
    assert!(age < 5_000, "{health}");

    assert_eq!(call(&api, "GET /wake", "").0, 405);
    assert_eq!(call(&api, "GET /", "").0, 404);
    assert!(p.out.try_recv().is_err(), "a rejected request produced an event");
}

#[test]
fn api_token() {
    let mut command = listen(16_000, &["--stdin", "--http", "0.0.0.0:0"]);
    let p = Running::start(command.env("NAIA_HTTP_TOKEN", "secret"));
    let api = p.api().replace("0.0.0.0", "127.0.0.1");
    assert_eq!(call(&api, "POST /wake", "").0, 401);
    assert_eq!(call(&api, "POST /wake", "Authorization: Bearer wrong\r\n").0, 401);
    assert_eq!(call(&api, "GET /health", "").0, 200);
    assert!(p.out.try_recv().is_err(), "event without a token");
    assert_eq!(call(&api, "POST /wake", "Authorization: Bearer secret\r\n").0, 200);
    assert!(p.event().contains(r#""source":"api""#));
}

/// A web page opened on the same device must not be able to call NAIA.
#[test]
fn api_without_token_rejects_browsers() {
    let p = Running::start(&mut listen(16_000, &["--stdin", "--http", "127.0.0.1:0"]));
    let api = p.api();
    assert_eq!(call(&api, "POST /wake", "Origin: https://example.com\r\nContent-Type: text/plain\r\n").0, 403);
    assert!(p.out.try_recv().is_err(), "a browser request produced an event");
}

/// Another program may run `naia-wake-cli` without ever reading its stdout. The pipe fills up, but the API stays alive.
#[test]
fn unread_stdout_does_not_block_the_api() {
    let mut command = listen(16_000, &["--stdin", "--http", "127.0.0.1:0"]);
    let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let err = lines(child.stderr.take().unwrap());
    let api = err.recv_timeout(LONG).unwrap().trim_start_matches("API: http://").to_string();
    for _ in 0..1_200 {
        assert_eq!(call(&api, "POST /wake", "").0, 200);
    }
    assert!(call(&api, "GET /health", "").1.contains(r#""wakes":1200"#));
    assert!(err.recv_timeout(LONG).unwrap().contains("stdout: queue full"));
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn api_on_network_needs_token() {
    let output = listen(16_000, &["--stdin", "--http", "0.0.0.0:0"]).env("NAIA_HTTP_TOKEN", "").output().unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8(output.stderr).unwrap().contains("NAIA_HTTP_TOKEN must be set"));
}

fn connect(address: &str) -> TcpStream {
    let socket = TcpStream::connect(address).unwrap();
    socket.set_read_timeout(Some(LONG)).unwrap();
    socket
}

/// Stuck clients: half send nothing at all, half trickle headers without ever finishing.
#[test]
fn stuck_clients_do_not_block_anyone() {
    let (rate, pcm) = one_wake();
    let mut p = Running::start(&mut listen(rate, &["--stdin", "--http", "127.0.0.1:0"]));
    let api = p.api();
    let connected = Instant::now();
    let stuck: Vec<_> = (0..20).map(|_| connect(&api)).collect();
    let stuck: Vec<_> = stuck
        .into_iter()
        .enumerate()
        .map(|(n, mut socket)| {
            if n % 2 == 0 {
                let mut writer = socket.try_clone().unwrap();
                writer.write_all(b"POST /wake HTTP/1.1\r\nX: ").unwrap();
                thread::spawn(move || {
                    while writer.write_all(b"x").is_ok() {
                        thread::sleep(Duration::from_millis(200));
                    }
                });
            }
            thread::spawn(move || {
                let mut answer = Vec::new();
                let _ = socket.read_to_end(&mut answer); // cut off, with or without a reset
                (answer, connected.elapsed())
            })
        })
        .collect();

    for _ in 0..10 {
        let started = Instant::now();
        assert_eq!(call(&api, "GET /health", "").0, 200);
        assert!(started.elapsed() < Duration::from_secs(1), "{:?}", started.elapsed());
    }
    p.feed(&pcm);
    assert_voice(&p.event());
    assert!(connected.elapsed() < Duration::from_secs(4), "the stuck clients were cut off before the test");

    for client in stuck {
        let (answer, after) = client.join().unwrap();
        assert!(answer.is_empty(), "{answer:?}");
        assert!((4.5..8.0).contains(&after.as_secs_f64()), "cut off after {after:?}");
    }
    assert!(p.out.try_recv().is_err(), "incomplete headers produced an event");
}

/// RAM use is read from /proc.
#[cfg(target_os = "linux")]
#[test]
fn huge_content_length_costs_nothing() {
    let (rate, pcm) = one_wake();
    let mut p = Running::start(&mut listen(rate, &["--stdin", "--http", "127.0.0.1:0"]));
    let api = p.api();
    // The API opens before the model has loaded, so RAM is only compared once detection is running.
    p.feed(&pcm);
    assert_voice(&p.event());
    assert_eq!(call(&api, "GET /health", "").0, 200);
    let ram = || {
        let status = fs::read_to_string(format!("/proc/{}/status", p.child.id())).unwrap();
        let line = status.lines().find(|l| l.starts_with("VmHWM:")).unwrap();
        line.split_whitespace().nth(1).unwrap().parse::<u64>().unwrap()
    };
    let before = ram();
    for length in ["99999999999", "70368744177664", "99999999999999999999999999"] {
        assert_eq!(call(&api, "POST /wake", &format!("Content-Length: {length}\r\n")).0, 200);
        assert!(p.event().contains(r#""source":"api""#));
    }
    assert!(ram() < before + 2_000, "RAM grew from {before} to {} kB", ram());
}

#[test]
fn malformed_requests() {
    let p = Running::start(&mut listen(16_000, &["--stdin", "--http", "127.0.0.1:0"]));
    let api = p.api();
    let status = |request: &str| raw(&api, request).split(' ').nth(1).unwrap_or_default().to_string();
    let started = Instant::now();
    assert_eq!(status("garbage\r\n"), "400");
    assert_eq!(status("\u{16}\u{3}\u{1}\r\n\r\n"), "400");
    assert_eq!(status("POST /wake SMTP/1.1\r\n\r\n"), "400");
    assert!(started.elapsed() < Duration::from_secs(2), "a garbage line waited for the deadline");

    // The program may disconnect while headers are still being sent, so write and read errors are normal here.
    let mut socket = connect(&api);
    let _ = write!(socket, "POST /wake HTTP/1.1\r\nX: {}\r\n\r\n", "x".repeat(100_000));
    let mut answer = Vec::new();
    let _ = socket.read_to_end(&mut answer);
    assert!(answer.is_empty() || answer.starts_with(b"HTTP/1.1 431 "), "{}", String::from_utf8_lossy(&answer));

    // The client leaves before its headers are complete.
    let mut socket = connect(&api);
    socket.write_all(b"POST /wake HTTP/1.1\r\nHost: x\r\n").unwrap();
    socket.shutdown(Shutdown::Write).unwrap();
    let mut answer = String::new();
    socket.read_to_string(&mut answer).unwrap();
    assert!(answer.starts_with("HTTP/1.1 400 "), "{answer}");

    assert!(p.out.try_recv().is_err(), "a malformed request produced an event");
    assert_eq!(call(&api, "POST /wake?from=test", &format!("X: {}\r\n", "x".repeat(7_000))).0, 200);
    p.event();
}

#[test]
fn too_many_connections_get_503() {
    let p = Running::start(&mut listen(16_000, &["--stdin", "--http", "127.0.0.1:0"]));
    let api = p.api();
    let mut idle: Vec<_> = (0..40).map(|_| connect(&api)).collect();
    for socket in &mut idle[32..] {
        let mut answer = String::new();
        socket.read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with("HTTP/1.1 503 "), "{answer}");
        assert!(answer.ends_with(r#"{"error":"too many connections"}"#), "{answer}");
    }
    drop(idle);
    thread::sleep(Duration::from_millis(500));
    assert_eq!(call(&api, "POST /wake", "").0, 200);
    p.event();
}

#[test]
fn real_curl() {
    let body = folder("curl").join("body");
    fs::write(&body, vec![b'x'; 100_000]).unwrap();
    let body = format!("@{}", body.display());
    let mut command = listen(16_000, &["--stdin", "--http", "127.0.0.1:0"]);
    let p = Running::start(command.env("NAIA_HTTP_TOKEN", "secret"));
    let url = format!("http://{}/wake", p.api());
    let curl = |token: &str, extra: &[&str]| {
        let mut command = Command::new("curl");
        command.args(["-sS", "--max-time", "20", "-w", " %{http_code}", "-H"]);
        let output = command.arg(format!("authorization: Bearer {token}")).args(extra).arg(&url).output().unwrap();
        assert!(output.status.success(), "{extra:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    let bodies: [&[&str]; 3] = [
        &["-X", "POST"],
        &["--data-binary", &body, "-H", "Expect: 100-continue"],
        &["--data-binary", &body, "-H", "Expect:"],
    ];
    for extra in bodies {
        assert_eq!(curl("secret", extra), r#"{"ok":true} 200"#, "{extra:?}");
        assert!(p.event().contains(r#""source":"api""#));
        assert_eq!(curl("wrong", extra), r#"{"error":"wrong token"} 401"#, "{extra:?}");
    }
    assert!(p.out.try_recv().is_err(), "a wrong token produced an event");
}

/// A broken token must not leave the API open without a token.
#[test]
fn invalid_token_does_not_open_the_api() {
    use std::os::unix::ffi::OsStrExt;
    let mut command = listen(16_000, &["--stdin", "--http", "127.0.0.1:0"]);
    let p = Running::start(command.env("NAIA_HTTP_TOKEN", std::ffi::OsStr::from_bytes(b"sec\xffret")));
    assert_eq!(call(&p.api(), "POST /wake", "").0, 401);
}

/// Too many connections use up the limit of open files; the API must recover after those connections are closed.
#[test]
fn api_recovers_from_too_many_connections() {
    let mut command = Command::new("sh");
    command.args(["-c", "ulimit -n 24; exec \"$0\" listen --stdin --http 127.0.0.1:0", BIN]);
    let p = Running::start(command.env_remove("NAIA_HTTP_TOKEN"));
    let api = p.api();
    let flood: Vec<_> = (0..40).map(|_| TcpStream::connect(&api)).collect();
    p.log("API: cannot accept a connection");
    drop(flood);

    let deadline = Instant::now() + LONG;
    let recovered = || {
        let mut socket = TcpStream::connect(&api).ok()?;
        socket.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
        socket.write_all(b"GET /health HTTP/1.0\r\n\r\n").ok()?;
        let mut answer = String::new();
        socket.read_to_string(&mut answer).ok()?;
        answer.contains("microphone").then_some(())
    };
    while recovered().is_none() {
        assert!(Instant::now() < deadline, "the API did not recover");
        thread::sleep(Duration::from_millis(200));
    }
}

// ---- arecord ----

#[cfg(target_os = "linux")]
mod arecord {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// Fake `arecord`. `$run` = number of this call, `$dir` = its folder, `$dir/pcm` = one wake phrase.
    fn fake_arecord(test: &str, pcm: &[u8], script: &str) -> (PathBuf, String) {
        let dir = folder(test);
        fs::write(dir.join("pcm"), pcm).unwrap();
        let file = dir.join("arecord");
        let head = format!("#!/bin/sh\ndir='{}'\necho \"$@\" >> \"$dir/calls\"\n", dir.display());
        fs::write(&file, format!("{head}echo $$ > \"$dir/pid\"\nrun=$(wc -l < \"$dir/calls\")\n{script}\n")).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
        let path = format!("{}:{}", dir.display(), std::env::var("PATH").unwrap());
        (dir, path)
    }

    #[test]
    fn microphone_reconnects_and_stops_with_the_program() {
        let (rate, pcm) = one_wake();
        let script = r#"cat "$dir/pcm"; [ "$run" -lt 2 ] && exit 1; exec sleep 100"#;
        let (dir, path) = fake_arecord("reconnect", &pcm, script);
        let mut p = Running::start(listen(rate, &["--device", "plughw:1,0"]).env("PATH", path));
        assert_voice(&p.event());
        p.log("arecord stopped, trying again in 1 s");
        assert_voice(&p.event());

        let calls = fs::read_to_string(dir.join("calls")).unwrap();
        let want = format!("-q -t raw -f S16_LE -c 1 -r {rate} -D plughw:1,0");
        assert_eq!(calls.lines().collect::<Vec<_>>(), [&want, &want]);

        let pid = fs::read_to_string(dir.join("pid")).unwrap();
        let process = Path::new("/proc").join(pid.trim());
        assert!(process.exists());
        assert!(p.terminate().success());
        assert!(!process.exists(), "arecord is still alive");
    }

    /// The microphone is not there yet when the device starts: the delay grows, and the program does not give up.
    #[test]
    fn microphone_retry_backs_off() {
        let (dir, path) = fake_arecord("backoff", &[], "exit 1");
        let mut p = Running::start(listen(16_000, &[]).env("PATH", path));
        for seconds in [1, 2, 4] {
            assert!(p.log("trying again").contains(&format!("in {seconds} s")));
        }
        assert_eq!(fs::read_to_string(dir.join("calls")).unwrap().lines().count(), 3);
        assert!(p.terminate().success(), "did not stop while waiting");
    }

    #[test]
    fn stalled_microphone_is_restarted() {
        let (rate, pcm) = one_wake();
        let script = r#"[ "$run" -lt 2 ] && exec sleep 100; cat "$dir/pcm"; exec sleep 100"#;
        let (_, path) = fake_arecord("stall", &pcm, script);
        let p = Running::start(listen(rate, &[]).env("PATH", path));
        p.log("no audio for");
        assert_voice(&p.event());
    }

    #[test]
    fn missing_arecord_is_explained() {
        let mut devices = Command::new(BIN);
        devices.arg("devices");
        for mut command in [listen(16_000, &[]), devices] {
            let output = command.env("PATH", folder("empty")).output().unwrap();
            assert!(!output.status.success());
            assert!(String::from_utf8(output.stderr).unwrap().contains("sudo apt install alsa-utils"));
        }
    }

    #[test]
    fn devices_lists_names_for_the_device_option() {
        let list =
            r#"printf 'null\n    Discard\nplughw:CARD=Mic,DEV=0\n    USB Mic, USB Audio\n    Hardware device\n'"#;
        let (dir, path) = fake_arecord("devices", &[], list);
        let output = Command::new(BIN).arg("devices").env("PATH", path).output().unwrap();
        assert!(output.status.success());
        assert_eq!(String::from_utf8(output.stdout).unwrap(), "plughw:CARD=Mic,DEV=0\tUSB Mic, USB Audio\n");
        assert_eq!(fs::read_to_string(dir.join("calls")).unwrap(), "-L\n");
    }

    #[test]
    fn no_devices_is_an_error() {
        let (_, path) = fake_arecord("no-devices", &[], "echo null");
        let output = Command::new(BIN).arg("devices").env("PATH", path).output().unwrap();
        assert!(!output.status.success() && output.stdout.is_empty());
        assert!(String::from_utf8(output.stderr).unwrap().contains("no microphone"));
    }
}
