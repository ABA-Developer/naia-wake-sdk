# NAIA Wake SDK

Detects the wake phrases "Hi NAIA", "Halo NAIA", and "Hei NAIA" in live audio. It runs on your own device, without an
internet connection, and answers about 0.3 seconds after the phrase ends (median, measured with an earlier model).

It is a wake word detector, not speech to text: it only tells you that NAIA was called. The SDK is source-available and
free for noncommercial use; see [Licence](#licence).

## Pick a package

| You are building | Use | Documentation |
|---|---|---|
| A backend or meeting server in Go | Go package, no cgo | [bindings/go](bindings/go/README.md) |
| A JavaScript or TypeScript backend | Node.js and Bun package | [bindings/node](bindings/node/README.md) |
| A Python backend or script | Python package | [bindings/python](bindings/python/README.md) |
| An Android or iOS app | Flutter package | [bindings/flutter](bindings/flutter/README.md) |
| A Rust program | The `naia-wake` crate | [crates/naia-wake](crates/naia-wake/README.md) |
| Anything on Linux or macOS, without writing code | The `naia-wake-cli` program | [crates/naia-wake-cli](crates/naia-wake-cli/README.md) |
| Nothing yet, just trying it on a Mac | The demo app | [Run the demo](#demo-app-for-mac) |

## Install

You do not need a GitHub account. Code examples, options, and error handling are in the documentation of each package.

### Go

```sh
go get github.com/ABA-Developer/naia-wake-sdk/bindings/go@v1.2.0
```

### Node.js and Bun

```sh
npm install git+https://github.com/ABA-Developer/naia-wake-sdk.git#node-v1.2.0
```

```sh
bun add git+https://github.com/ABA-Developer/naia-wake-sdk.git#node-v1.2.0
```

### Python

```sh
uv add "naia-wake @ git+https://github.com/ABA-Developer/naia-wake-sdk.git@v1.2.0#subdirectory=bindings/python"
```

```sh
pip install "naia-wake @ git+https://github.com/ABA-Developer/naia-wake-sdk.git@v1.2.0#subdirectory=bindings/python"
```

### Flutter

Add this to `pubspec.yaml`, then run `flutter pub get`:

```yaml
dependencies:
  naia_wake:
    git:
      url: https://github.com/ABA-Developer/naia-wake-sdk.git
      path: bindings/flutter
      ref: v1.2.0
```

Your app also needs microphone permission on Android and iOS. The
[Flutter documentation](bindings/flutter/README.md) shows how.

### Rust

Add this to `Cargo.toml`:

```toml
[dependencies]
naia-wake = { git = "https://github.com/ABA-Developer/naia-wake-sdk.git", tag = "v1.2.0" }

# Keeps a plain `cargo run` fast enough for live audio.
[profile.dev.package.naia-wake]
opt-level = 3
```

### naia-wake-cli

For Linux and macOS. It installs to `~/.local/bin`, without `sudo`:

```sh
curl -fsSL https://raw.githubusercontent.com/ABA-Developer/naia-wake-sdk/main/install.sh | sh
```

List your microphones, then start listening:

```sh
naia-wake-cli devices
naia-wake-cli listen
```

On Linux the microphone is read through `arecord`, from the `alsa-utils` package.

## How it works

Every package follows the same pattern:

1. Set up the engine **once**, when your application starts.
2. Create **one detector per audio stream**: one microphone, or one meeting participant.
3. Send **mono audio all the time, including silence**. Chunks can have any length, and the sample rate can be anything
   from 8,000 to 192,000 Hz.
4. Each wake phrase gives one detection, with its position in the stream and a score from 0 to 1.

A detector remembers earlier sound, so do not create a new one for every utterance. Call `reset` only when the stream
was interrupted. When the audio stops, for example because the microphone is switched off, send one second of silence.
Otherwise a phrase that was just spoken can stay stuck in the detector.

The SDK does not open the microphone, store audio, or send anything. `naia-wake-cli` does open the microphone, and it
only sends a message to the webhook that you set.

## Sensitivity

| Mode | Minimum score | Use it for |
|---|---|---|
| Normal (default) | 73% | Servers, meetings, and most applications |
| High | 50% | Noisy places, when an occasional false wake is fine |
| Your own threshold | 1 to 99% | When you have measured with your own audio |

After a detection there is a cooldown of 1.5 seconds, so that one phrase is not counted twice. You can change it.

## Platforms

The engine uses only the CPU, on purpose: no Vulkan, Metal, or CUDA. It gives the same results everywhere, from servers
without a GPU to laptops, phones, and small ARM boards.

| | Go | Node.js, Bun | Python | Rust | `naia-wake-cli` | Flutter |
|---|---|---|---|---|---|---|
| Linux x64 | yes | yes | yes | yes | yes | for tests only |
| Linux arm64 | yes | yes¹ | yes | yes | yes | – |
| Linux armv7 (32-bit) | – | – | yes | yes | yes | – |
| macOS arm64 | yes¹ | yes | yes | yes | yes³ | for tests only |
| macOS x64 | yes¹ | yes¹ | yes¹ | yes¹ | yes³ | for tests only¹ |
| Windows x64 | yes¹ | yes¹ | – | yes¹ | through WSL² | – |
| Android arm64, armv7, x64 | – | – | – | – | – | yes |
| iOS arm64 | – | – | – | – | – | yes¹ |

¹ Should work, but we have not tested it there. ² WSL uses the Linux file; we have not tested its microphone. ³ Tested
with WAV files on an Apple silicon Mac, and the x64 version through Rosetta. We have not tested the Mac microphone or
Intel Macs.

The Python package needs a Linux with glibc, so Alpine is not supported.

## CPU load

For one audio stream, measured on a laptop with an Intel i5-1334U:

| Package | CPU per second of audio | Share of one core |
|---|---|---|
| Rust, `naia-wake-cli` | 8 ms (Mac M2: 9 ms) | about 1% |
| Python | 8.5 ms | about 1% |
| Node.js, Bun | 19 ms | about 2% |
| Go | 46 ms | about 5% |

Go and Node.js run the same engine as WASM. That is heavier, but nothing has to be compiled. An x64 processor without
AVX2 needs about twice as much. 32-bit ARM is heavier still, so choose a 64-bit OS if you can. We have not measured the
load on phones or on a Raspberry Pi.

## Accuracy

These results come from long streams, like those from a microphone, with voices
the model never heard in training:

| Material | Normal | High |
|---|---|---|
| Wake phrase detected, 72 synthetic voices, clean | 99% | 100% |
| Wake phrase detected, same voices, from far away | 98% | 98% |
| Wake phrase detected, same voices, many people talking | 80% | 85% |
| "Hi NAIA" from one real person: clean / reverberant / noisy | 100 / 98 / 88% | 100 / 100 / 97% |
| "NAIA" without a greeting that still triggers, same person | 0 to 6% | 0 to 6% |
| False wakes in 3.6 hours of people reading text aloud | 0 | 1 |

## Demo app for Mac

The demo listens to the microphone and shows every detection. It needs the Xcode Command Line Tools, Rust, and the Tauri
CLI. The script tells you what is missing and how to install it.

```sh
git clone https://github.com/ABA-Developer/naia-wake-sdk.git
bash naia-wake-sdk/apps/demo/run-on-mac.sh
```

## Limits

- Only one real person has been tested so far. All other test voices are synthetic.
- "Hai Naya" also triggers, because it sounds the same. Very similar names, such as "Halo Gaia" or "Hai Maya", sometimes
  get through.
- "NAIA" without a greeting can trigger when it is the very first sound after a detector starts or after `reset`. In the
  middle of a stream this is rare: about 0.2 to 0.9% on Normal.
- Not tested yet: a real iOS app, physical phones, Intel Macs, and the Mac microphone through `naia-wake-cli`. Linux on
  ARM has only been tested in an emulator, not on a physical Raspberry Pi.

## Licence

The code and the model are source-available under the [PolyForm Noncommercial License 1.0.0](LICENSE.md).

- **Noncommercial use** is free, including personal projects, study, and research.
- **Commercial use** needs written permission from Nusapala Berkah Autonomous, which holds the copyright and all
  commercial rights. To ask for it, [open an issue](https://github.com/ABA-Developer/naia-wake-sdk/issues).
- **About the model:** it was trained on synthetic voices, with recorded speech from
  [FLEURS](https://huggingface.co/datasets/google/fleurs) (CC BY 4.0) in the background. Part of the synthetic voices
  come from non-commercial data. Permission from Nusapala Berkah Autonomous does not settle the terms of that data, so
  get legal advice before you use the model commercially.
- "NAIA" is a name of Nusapala Berkah Autonomous.

If you ship a product that contains the SDK, include [LICENSE.md](LICENSE.md), [NOTICE](NOTICE), and
[LICENSES](LICENSES). Parts made by others keep their own licences, which are listed in the NOTICE file.

Want to change the SDK itself? Read [AGENTS.md](AGENTS.md).
