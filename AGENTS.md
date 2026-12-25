# NAIA Wake SDK developer guide

This file is for people and agents who change this repo. Users of the SDK should read [README.md](README.md) instead.

## Before you commit

```sh
bash scripts/check.sh
```

`check.sh` stops at the first failure and skips parts whose tools are not installed. CI runs the same script on pull
requests. To save Actions minutes, pushing to `main` does not trigger CI.

When you touch the engine, fbank, resampler, or model, the long parity check must pass too; see
[Engine rules](#engine-rules).

## Two rules that shape everything

1. **Detection logic lives only in Rust**, in `crates/naia-wake`. This includes resampling, features, scores,
   thresholds, and cooldown. The CLI and the packages for Go, Node.js, Python, and Flutter are thin
   wrappers: they load the engine, pass audio in, and turn results and errors into the types of their language. If a
   wrapper needs new behaviour, add it to the Rust core and expose it through the C ABI.
2. **CPU only.** The engine must run anywhere on x86 and ARM, so no Vulkan, Metal, or CUDA.

## Language and documentation

- Everything is in plain, short English: code, comments, messages, tests, and documentation. Indonesian appears only as
  data, such as spoken phrases, clip file names, and the text stored inside the model file.
- Lines are at most 120 columns wide, except table rows, commands that users copy, and licence texts.
- Do not put a `# comment` after a command in a shell block, because interactive zsh treats it as an argument.
- `README.md` is the general overview: which package to pick, install commands, shared concepts, accuracy, and limits.
  Anything specific to one package belongs in that package's own README: `bindings/go`,
  `bindings/node`, `bindings/python`, `bindings/flutter`, `crates/naia-wake`, `crates/naia-wake-cli`. Do not repeat
  accuracy numbers there; link to the main README.
- The install commands in the main README and in the package READMEs must be identical.
- When you change a public API, an option, or an error, update that package's README in the same commit. The Rust
  examples are compiled by `cargo test`; run the Go, Node, Python, and Dart ones yourself.
- Never claim that something is tested when it is not. The README marks what is untested; keep those marks correct.
- This repo is written for the public. Keep server names, internal paths, personal data, and training notes out of it.
- Call the SDK "source-available", not "open source".

## Repo map

| Folder | Contents |
|---|---|
| `crates/naia-wake` | Core: resampler, fbank, engine, decision. No dependencies |
| `crates/naia-wake-ffi` | C ABI, header in `include/naia_wake.h`. Used by Go and Node (as WASM), Python, and Flutter |
| `crates/naia-wake-cli` | `naia-wake-cli`, the ready-made program for Linux and macOS. The service file is in `systemd/` |
| `install.sh` | Installs `naia-wake-cli` from the GitHub release. Users fetch it from `main` |
| `bindings/go`, `bindings/python`, `bindings/flutter` | Packages with committed prebuilt binaries and their own copy of the model |
| `package.json`, `bindings/node` | Node.js and Bun package. Uses the files in `bindings/go` and `models` |
| `apps/demo` | Tauri app for Mac, outside the Cargo workspace |
| `models` | `naia-wake.naia`, the finished model |
| `testdata/clips` | 40 synthetic clips. Those in `wake/` must trigger once; those in `other/` must not trigger |
| `testdata/golden` | Reference values from ONNX Runtime, Kaldi, and sherpa-onnx |
| `scripts` | Check, build, and release |
| `LICENSE.md`, `NOTICE`, `LICENSES` | SDK licence, third-party parts, and their licence texts |

The ready-made program is always called **`naia-wake-cli`**: binary, service, system user, and release files. It is not
an SDK, and it is not specific to Raspberry Pi.

## Signal path

```
mono audio → 16 kHz → 80 log-mel per 10 ms → listener → 320 values per 40 ms → 3 heads → score → decision
```

- **Listener**: a pretrained Zipformer encoder from k2-fsa, used as it is. **Head**: our own small network that
  recognises greeting + NAIA in the listener output. The final score is the mean logit of three heads.
- The listener runs every 0.32 s and produces 8 scores at a time. It has memory, so use one detector per stream and do
  not call `reset()` between utterances.
- Decision: the score crosses the threshold, with a minimum gap of 1.5 s. Normal = logit 1 (73%), High = logit 0 (50%).
  The thresholds are stored inside the model file, not in the code.
- Latency from the end of the utterance to the detection: 0.28 s median, 0.68 s at most (measured with an earlier
  model, 12 clips × 16 offsets). Processing only advances when audio arrives, so end a stopped stream with one second of
  silence.

## Engine rules

- **ONNX Runtime is the reference.** Two checks compare the engine with it, and both require a logit difference below
  0.001:
  - The short one is `matches_onnx_runtime` in `detector/tests.rs`. It runs in `check.sh` and compares with
    `testdata/golden/clips.logits`, so this repo needs no ONNX files.
  - The long one lives in the private training repository, which has the ONNX models. It runs the ignored test
    `dump_for_parity` of this repo on hours of audio, and also requires zero changed decisions. On 3.6 hours of speech
    the difference was 0.0002. **Run it for every change to the engine, fbank, resampler, or model.** If you have no
    access, say so in the pull request and ask a maintainer to run it.
- Do not regenerate the files in `testdata/golden` to make a test pass. They change only together with the model or the
  feature definition.
- **The SIMD kernels are written by hand** in `engine/kernel.rs`, because LLVM fails to vectorise them and the result is
  4 times slower. The code path is selected through `PATH`; add a new one to `Engine::paths()` so that it is tested.
- Avoid nested iterators and variable-size copies in the innermost loops; they once cost 15% of the time.
- Compare speed by alternating with the old version (`cargo run --release -p naia-wake --example speed`). On a busy
  machine the same number can vary 2 to 3 times.
- The resampler must be windowed-sinc and fbank must match kaldi-native-fbank, because the head expects exactly those
  features.
- Results must not depend on the size of the audio chunks.
- Near-zero values are flushed to zero before fbank and the resampler. Without this, a microphone muted by a filter
  triples the CPU load.
- C ABI version 1 and the public API of every package are frozen. Changes that break users need a new major version.
- Models are stored as plain git files, not LFS. Cargo and Go do not fetch LFS content.

| Load of one stream | CPU ms per second of audio |
|---|---|
| Intel i5-1334U (AVX2) / Mac M2 (NEON) | 8 / 9 |
| Python through the C ABI, same Intel | 8.5 |
| Node.js or Bun through WASM, same Intel | 19 |
| Go through WASM, same Intel | 46, about 20 streams per core; plan for 7 to 10 |

Without AVX2 (the SSE2 path) the load roughly doubles. 32-bit ARM uses the scalar path, so prefer a 64-bit OS on
Raspberry Pi. Real phones and Raspberry Pi hardware have not been measured.

## Installing a new model

Models are trained in a private repository. Its delivery script writes these files into a clean checkout of the SDK:

- `models/naia-wake.naia`, the finished model
- `testdata/golden/clips.logits`, the ONNX Runtime scores of that model for the clips in `testdata/clips`
- `testdata/golden/fbank.txt`, the reference audio features. It only changes when the features change

To install them:

1. Commit the changed files together.
2. Run `cargo test --release -p naia-wake`. These tests in `detector/tests.rs` and `model/tests.rs` prove the delivery:

   | Test | What it proves |
   |---|---|
   | `accepts_the_real_file` | The file is intact and the engine knows its format |
   | `matches_onnx_runtime`, `every_simd_path_agrees` | The engine gives the ONNX Runtime scores on every code path |
   | `each_clip_alone`, `clips_in_one_stream` | All 16 wake clips trigger once, and the 24 others never do |
   | `detection_time_matches_the_reference` | Detections come at the moment the score crosses the Normal threshold |
   | `threshold_is_a_score` | Normal, High, and custom thresholds keep their meaning |

3. If the thresholds changed, update the numbers in `threshold_is_a_score` (High = logit 0) and
   `detection_time_matches_the_reference` (Normal = logit 1), the lowest score of 0.7 in
   `bindings/node/test/index.test.js` and `bindings/python/tests/test_detector.py`, the "Signal path" section here, and
   the Sensitivity table in `README.md`.
4. Update Accuracy and Limits in `README.md` with the results that come with the model. Say in the release notes if
   scores cannot be compared with those of the old model.
5. If the source or the changes of the listener differ, update `NOTICE`.
6. Rebuild the packages, because each has its own copy of the model: in `scripts/`, run `build-go.sh`,
   `build-flutter.sh linux android apple`, and then `build-python.sh`. `release.sh` does this too. Node.js reads
   `models/` directly.
7. Run `check.sh`, and have the long parity check run in the training repository.

A model with another architecture also needs a new engine and a new format version. An old SDK then refuses the file
instead of giving wrong scores.

## Packages and programs

- **Go**: one WASM instance uses only one core, so each detector gets its own instance (about 21 MB) until `Workers`
  runs out. Filling instances first once delayed detections by 11 seconds on a busy machine. `maxAmplitude` mirrors
  `MAX_AMPLITUDE` in `detector.rs`.
- **Node.js and Bun**: `package.json` is in the repo root because npm cannot install a subfolder of a Git repo. Its
  `files` list decides what npm installs, so add new runtime files there. Bun ignores that list and installs the whole
  commit, so users install from the tag `node-vX.Y.Z`, which contains only the package (`scripts/tag-node.sh`). The
  package loads `bindings/go/naia_wake.wasm` and `models/naia-wake.naia` directly; do not copy them. Add no
  dependencies and no install scripts, because users install straight from Git. Calls are synchronous. After a WASM
  trap the memory cannot be trusted, so the whole `Engine` stops.
- **Python**: plain `ctypes`, so one wheel serves every Python version from 3.9. `scripts/build-python.sh` builds the
  Linux libraries against glibc 2.17 and copies the macOS ones from `bindings/flutter/prebuilt`, so run
  `build-flutter.sh apple` first. After an engine change, rebuild before you run the Python tests: they use the
  committed libraries. Alpine (musl) and Windows are not supported.
- **Flutter**: the oldest supported version is 3.38.1, and Flutter pins the version of `meta`. When you change
  dependencies, try `flutter pub get` on 3.38.1 and on the latest version; `check.sh` only uses the Flutter in PATH. The
  asset name in `hook/build.dart` must match the file that contains `@Native`. `example/` only stores the permission
  manifests; its `android` and `ios` folders are generated by `flutter create`, because no single Gradle layout works on
  both 3.41 and 3.50.
- **iOS**: the library is linked with Rust's own `ld64.lld` and the symbol lists in `scripts/apple-sdk`, so Xcode is not
  needed. Never import Apple "required reason APIs" such as `fstat`, because Flutter cannot ship their privacy manifest
  yet. It has never run in a real iOS app; test it with the `Flutter iOS` workflow. That workflow runs on macOS, which
  costs about 10 times the Linux rate, so ask before you start it.
- **naia-wake-cli**: Linux records through `arecord`, so the binaries stay static; macOS uses CoreAudio through `cpal`.
  `--stdin` and `wav` work the same everywhere, so test the detection with those. `check.sh` on Linux does not compile
  the macOS code; `build-cli.sh` does. With ALSA, use `plughw:1,0`, not `hw:1,0`. There is no Windows build; use WSL.
  Its API is plain HTTP, so anyone sniffing the same network can read the token. A greeting can reach the webhook twice
  when the reply is late.
- **install.sh**: needs no token. If `GITHUB_TOKEN` is set, it reads the release through the GitHub API instead. It must
  run in any POSIX `sh`, and it never installs a file whose checksum does not match.
- **Demo app**: builds only on macOS, and `check.sh` does not cover it. Run `cargo test` in `apps/demo/src-tauri` on a
  Mac after changing it.

## Data and licences

- Recordings of real people are never stored in this repo. The clips in `testdata/clips` are synthetic.
- The SDK is licensed under PolyForm Noncommercial 1.0.0. `LICENSE.md` contains the licence text word for word; do not
  edit that part.
- Ship `LICENSE.md`, `NOTICE`, and `LICENSES/` with every product. The build scripts join them into the `LICENSE` file
  of the Go, Flutter, and Python packages, so never edit those files by hand. `licenses.py` does the same for
  `naia-wake-cli` and adds the licences of its Rust libraries.
- List every new third-party part in `NOTICE`.
- Part of the synthetic voices behind the model come from non-commercial data. Keep that statement in `README.md` and
  `NOTICE`, together with the line that permission for commercial use does not settle the terms of that data.

## Releasing

`bash scripts/release.sh X.Y.Z`, run on `main`, aligns the versions, builds every binary in `bindings/` and `dist/`,
runs the checks, commits, and creates the tags `vX.Y.Z`, `bindings/go/vX.Y.Z` (the only one Go recognises), and
`node-vX.Y.Z` (npm and Bun). It prints the push command and never pushes. Never move a tag that has been pushed.
Version 2 needs a new Go module path, so the script refuses it.

The script cannot run the long parity check. If the engine, fbank, resampler, or model changed since the last release,
that check must pass before you push.

The version is in `Cargo.toml` (workspace and demo), `pubspec.yaml`, `pyproject.toml`, and `package.json`. The script
changes all of them, and stops if one is left behind.

The script replaces `vX.Y.Z` in every README and stops if another version is still there. Write `vX.Y` when you mean an
older version.

There is no npm registry or PyPI package. Go, npm, Bun, uv, Flutter, and Cargo install from the Git tag, so the binaries
must be committed before tagging. Only `naia-wake-cli` comes from the GitHub release: upload everything in `dist/`,
because `install.sh` needs the file names unchanged and `SHA256SUMS`.
