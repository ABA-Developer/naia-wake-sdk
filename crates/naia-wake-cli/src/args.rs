//! Commands and command-line options.
use std::ffi::OsString;
use std::path::PathBuf;
use std::time::Duration;

use lexopt::prelude::*;
use naia_wake::{Config, Sensitivity};

pub const HELP: &str = "\
naia-wake-cli: detects the wake phrase \"Hi/Halo NAIA\", offline.

Usage:
  naia-wake-cli listen [OPTIONS]  Listen to the microphone and print one JSON line per wake phrase
  naia-wake-cli devices           List microphones: the name, then a description
  naia-wake-cli wav FILE...       Test WAV files

Options for listen:
  --device NAME        Microphone name from `naia-wake-cli devices` (default: chosen by the system)
  --stdin              Read little-endian mono PCM16 from stdin instead of the microphone
  --rate HZ            Sample rate, 8000 to 192000 (default 16000).
                       A macOS microphone always uses its own rate
  --sensitivity VALUE  normal, high, or a threshold from 0.01 to 0.99 (default normal)
  --cooldown SECONDS   Minimum time between detections (default 1.5)
  --webhook URL        Send every wake phrase to this URL with POST
  --http ADDRESS       Open the trigger API, for example 127.0.0.1:8765
                       (POST /wake and GET /health)

Environment variables:
  NAIA_WEBHOOK_TOKEN   Sent to the webhook as Authorization: Bearer
  NAIA_HTTP_TOKEN      Token for POST /wake; required if --http is not a loopback address

Other:
  -h, --help           Show this help
  -V, --version        Show the program and model versions
";

#[derive(Debug, PartialEq)]
pub enum Command {
    Help,
    Version,
    Devices,
    Wav(Vec<PathBuf>),
    Listen(Listen),
}

#[derive(Debug, PartialEq)]
pub struct Listen {
    pub device: Option<OsString>,
    pub stdin: bool,
    pub rate: u32,
    pub config: Config,
    pub webhook: Option<String>,
    pub http: Option<String>,
}

pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Command, lexopt::Error> {
    let mut args = lexopt::Parser::from_args(args);
    match args.next()? {
        None => Err("missing command".into()),
        Some(Short('h') | Long("help")) => Ok(Command::Help),
        Some(Short('V') | Long("version")) => Ok(Command::Version),
        Some(Value(name)) if name == "devices" => devices(args),
        Some(Value(name)) if name == "wav" => wav(args),
        Some(Value(name)) if name == "listen" => listen(args),
        Some(Value(name)) => Err(format!("unknown command: {}", name.to_string_lossy()).into()),
        Some(other) => Err(unknown(other)),
    }
}

fn devices(mut args: lexopt::Parser) -> Result<Command, lexopt::Error> {
    match args.next()? {
        None => Ok(Command::Devices),
        Some(Short('h') | Long("help")) => Ok(Command::Help),
        Some(other) => Err(unknown(other)),
    }
}

fn wav(mut args: lexopt::Parser) -> Result<Command, lexopt::Error> {
    let mut files = Vec::new();
    while let Some(arg) = args.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help),
            Value(path) => files.push(path.into()),
            other => return Err(unknown(other)),
        }
    }
    if files.is_empty() {
        return Err("missing WAV file".into());
    }
    Ok(Command::Wav(files))
}

fn listen(mut args: lexopt::Parser) -> Result<Command, lexopt::Error> {
    let mut o =
        Listen { device: None, stdin: false, rate: 16_000, config: Config::default(), webhook: None, http: None };
    while let Some(arg) = args.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help),
            Long("device") => o.device = Some(value(&mut args, "--device")?),
            Long("stdin") => o.stdin = true,
            Long("rate") => {
                o.rate = text(&mut args, "--rate")?
                    .parse()
                    .ok()
                    .filter(|hz| (8_000..=192_000).contains(hz))
                    .ok_or("--rate must be 8000 to 192000")?;
            }
            Long("sensitivity") => o.config.sensitivity = sensitivity(&text(&mut args, "--sensitivity")?)?,
            Long("cooldown") => {
                o.config.cooldown = text(&mut args, "--cooldown")?
                    .parse()
                    .ok()
                    .filter(|s| *s <= 3600.0)
                    .and_then(|s| Duration::try_from_secs_f64(s).ok())
                    .ok_or("--cooldown must be 0 to 3600 seconds, for example 1.5")?;
            }
            Long("webhook") => o.webhook = Some(text(&mut args, "--webhook")?),
            Long("http") => o.http = Some(text(&mut args, "--http")?),
            other => return Err(unknown(other)),
        }
    }
    if o.stdin && o.device.is_some() {
        return Err("choose one: --device or --stdin".into());
    }
    Ok(Command::Listen(o))
}

fn sensitivity(value: &str) -> Result<Sensitivity, lexopt::Error> {
    match value {
        "normal" => Ok(Sensitivity::Normal),
        "high" => Ok(Sensitivity::High),
        _ => value
            .parse()
            .ok()
            .filter(|p| (0.01..=0.99).contains(p))
            .map(Sensitivity::Threshold)
            .ok_or("--sensitivity must be normal, high, or 0.01 to 0.99".into()),
    }
}

fn value(args: &mut lexopt::Parser, name: &str) -> Result<OsString, lexopt::Error> {
    args.value().map_err(|_| format!("{name} needs a value").into())
}

fn text(args: &mut lexopt::Parser, name: &str) -> Result<String, lexopt::Error> {
    value(args, name)?.into_string().map_err(|_| format!("the value of {name} is not UTF-8").into())
}

fn unknown(arg: lexopt::Arg) -> lexopt::Error {
    let name = match arg {
        Short(c) => format!("-{c}"),
        Long(name) => format!("--{name}"),
        Value(v) => v.to_string_lossy().into_owned(),
    };
    format!("unknown option: {name}").into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(line: &str) -> Result<Command, String> {
        parse(line.split_whitespace().map(OsString::from)).map_err(|e| e.to_string())
    }

    fn options(line: &str) -> Listen {
        match run(line) {
            Ok(Command::Listen(o)) => o,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn listen_defaults() {
        let o = options("listen");
        assert_eq!((o.rate, o.stdin, o.config), (16_000, false, Config::default()));
        assert_eq!((o.device, o.webhook, o.http), (None, None, None));
    }

    #[test]
    fn listen_options() {
        let o = options("listen --device plughw:1,0 --rate=48000 --sensitivity 0.7 --cooldown 2.5 --http [::1]:80");
        assert_eq!(o.device, Some("plughw:1,0".into()));
        assert_eq!(o.rate, 48_000);
        assert_eq!(o.config.sensitivity, Sensitivity::Threshold(0.7));
        assert_eq!(o.config.cooldown, Duration::from_millis(2500));
        assert_eq!(o.http.as_deref(), Some("[::1]:80"));
        assert_eq!(options("listen --sensitivity high").config.sensitivity, Sensitivity::High);
    }

    #[test]
    fn wrong_values_are_rejected() {
        for (line, why) in [
            ("", "command"),
            ("hear", "hear"),
            ("devices --all", "--all"),
            ("wav", "file"),
            ("wav --rate 8000 a.wav", "--rate"),
            ("listen --rate 7999", "--rate"),
            ("listen --rate", "--rate"),
            ("listen --sensitivity 1", "--sensitivity"),
            ("listen --sensitivity NaN", "--sensitivity"),
            ("listen --cooldown -1", "--cooldown"),
            ("listen --cooldown inf", "--cooldown"),
            ("listen --stdin --device x", "choose one"),
            ("listen --token secret", "--token"),
        ] {
            let error = run(line).expect_err(line);
            assert!(error.contains(why), "{line}: {error}");
        }
    }

    #[test]
    fn help_and_files() {
        assert_eq!(run("--help"), Ok(Command::Help));
        assert_eq!(run("listen -h"), Ok(Command::Help));
        assert_eq!(run("devices"), Ok(Command::Devices));
        assert_eq!(run("wav a.wav b.wav"), Ok(Command::Wav(vec!["a.wav".into(), "b.wav".into()])));
    }
}
