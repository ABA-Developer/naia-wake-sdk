//! The `naia-wake-cli` program: listens for the wake phrase on a microphone or stdin, and tests WAV files.
mod args;
mod audio;
mod event;
mod listen;
mod microphone;
mod outbox;
mod server;
mod wav;
mod webhook;

use std::process::ExitCode;

use args::Command;

fn main() -> ExitCode {
    let result = match args::parse(std::env::args_os().skip(1)) {
        Ok(Command::Help) => {
            print!("{}", args::HELP);
            Ok(())
        }
        Ok(Command::Version) => {
            println!("naia-wake-cli {}, model {}", env!("CARGO_PKG_VERSION"), naia_wake::Model::bundled().version());
            Ok(())
        }
        Ok(Command::Wav(files)) => wav::run(&files),
        Ok(Command::Devices) => microphone::list(),
        Ok(Command::Listen(options)) => listen::run(options),
        Err(why) => Err(format!("{why}\nSee `naia-wake-cli --help`.")),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("naia-wake-cli: {why}");
            ExitCode::FAILURE
        }
    }
}
