# naia-wake-cli

A ready-made program for Linux and macOS: it listens to a microphone and reports as soon as someone says "Hi/Halo NAIA".
One file, no internet needed, and no code to write. You receive each report as a line of JSON, through a webhook, or
both.

## Install

```sh
curl -fsSL https://raw.githubusercontent.com/ABA-Developer/naia-wake-sdk/main/install.sh | sh
```

The script picks the right file, verifies its checksum, and installs it to `~/.local/bin` without `sudo`. On Linux the
microphone also needs `arecord`: `sudo apt install alsa-utils`, or the `alsa-utils` package of your distribution.

To choose a version or a folder, set `NAIA_VERSION` or `NAIA_INSTALL_DIR` in front of `sh`, for example
`| NAIA_VERSION=v1.2.0 sh`. The script also honours `GITHUB_TOKEN`.

| System | Processor | File in Releases |
|---|---|---|
| Linux, any distribution | x86-64 | `naia-wake-cli-linux-x64` |
| | 64-bit ARM, including Raspberry Pi 3, 4, 5, and Zero 2 | `naia-wake-cli-linux-arm64` |
| | ARMv7 with NEON, 32-bit OS | `naia-wake-cli-linux-armv7` |
| macOS 11 or later | Apple silicon | `naia-wake-cli-macos-arm64` |
| | Intel | `naia-wake-cli-macos-x64` |

ARMv6 (Raspberry Pi 1 and the first Zero) is not supported. Windows is not supported yet; use WSL.

Not tested yet: a Mac microphone through this program, Intel Macs, and physical Raspberry Pi hardware.

## Try it

List the microphones, then listen to the default one. Stop with Ctrl-C:

```sh
naia-wake-cli devices
naia-wake-cli listen
```

Every wake phrase is printed as one line:

```json
{"event":"wake","source":"voice","time":"2026-12-24T03:00:00.123Z","score":0.98}
```

`source` is `voice` for speech and `api` for a trigger through the API, which has no `score`. `time` is in UTC.

For another microphone, copy its name from the first column of `devices`. On Linux:

```sh
naia-wake-cli listen --device plughw:CARD=Device,DEV=0
```

On macOS:

```sh
naia-wake-cli listen --device "MacBook Pro Microphone"
```

It also works without a microphone, from a WAV recording or from another program through stdin:

```sh
naia-wake-cli wav recording.wav
ffmpeg -loglevel error -i recording.mp3 -af apad=pad_dur=1 -f s16le -ac 1 -ar 16000 - | naia-wake-cli listen --stdin
```

`apad` adds one second of silence, so that a wake phrase at the very end of the recording is still processed.

## Options for `listen`

| Option | Default | Meaning |
|---|---|---|
| `--device NAME` | system default | Microphone name from `naia-wake-cli devices` |
| `--stdin` | | Read little-endian mono PCM16 from stdin instead of the microphone |
| `--rate HZ` | 16000 | Sample rate, 8000 to 192000. A macOS microphone always uses its own rate |
| `--sensitivity VALUE` | `normal` | `normal`, `high`, or a threshold from 0.01 to 0.99 |
| `--cooldown SECONDS` | 1.5 | Minimum time between detections |
| `--webhook URL` | | Send every wake phrase with POST |
| `--http ADDRESS` | | Open the trigger API, for example `127.0.0.1:8765` |

If the microphone is unplugged or gets stuck, the program reconnects on its own, after a delay of 1 to 10 seconds.

## macOS microphone permission

The permission belongs to the app that runs this program, such as Terminal, iTerm, or VS Code. macOS asks for it the
first time you run `listen`. If you denied it, turn it on in **System Settings > Privacy & Security > Microphone**, then
close and reopen the app.

- Without `--device`, the program uses the microphone that is the default when it starts or reconnects.
- Run it from a terminal app. A `launchd` service is not supported yet, because it cannot ask for the permission.

## Run as a service on Linux

This suits devices that are always on, such as a Raspberry Pi. It needs systemd and the program installed as above:

```sh
curl -fsSLO https://github.com/ABA-Developer/naia-wake-sdk/releases/latest/download/naia-wake-cli.service
sudo install -m 755 ~/.local/bin/naia-wake-cli /usr/local/bin/naia-wake-cli
sudo install -m 644 naia-wake-cli.service /etc/systemd/system/
sudo useradd --system --no-create-home --groups audio naia-wake-cli
sudo install -m 600 /dev/null /etc/naia-wake-cli.env
sudo nano /etc/naia-wake-cli.env
```

Contents of `/etc/naia-wake-cli.env`, where the [tokens](#tokens) go too:

```sh
NAIA_OPTS=--device plughw:CARD=Device,DEV=0 --webhook https://example.com/naia --http 127.0.0.1:8765
```

The service runs without a desktop session, so choose a `plughw:...` name, not `pipewire` or `pulse`. Start it and
follow its log:

```sh
sudo systemctl daemon-reload
sudo systemctl enable --now naia-wake-cli
journalctl -u naia-wake-cli -f
```

After changing the settings, run `sudo systemctl restart naia-wake-cli`.

## Webhook

Every wake phrase is sent as a `POST` with the JSON shown above. Answer with a 2xx status within 10 seconds.

- After a failure it is sent again, up to three attempts in total. The same wake phrase **can arrive twice** if your
  answer is late.
- A redirect (301, 302) counts as a failure, so use the final address.
- At most 32 wake phrases wait in the queue. Any more are dropped and noted in the log.

## Trigger API

Useful for a button or another program that wants to call NAIA without speech.

| Request | Answer |
|---|---|
| `POST /wake` | `{"ok":true}`, and the wake event goes to stdout and the webhook |
| `GET /health` | `{"microphone":"connected","last_audio_age_ms":12,"wakes":3}` |

`/health` always answers 200, even when the microphone is unplugged, so check the contents.

## Tokens

| Variable | Purpose |
|---|---|
| `NAIA_HTTP_TOKEN` | Required if `--http` is open to the network, for example `0.0.0.0:8765`. Protects `POST /wake` |
| `NAIA_WEBHOOK_TOKEN` | Sent to the webhook |

Both use the `Authorization` header with the `Bearer` scheme. To try the API from another computer:

```sh
curl -X POST -H "Authorization: Bearer $TOKEN" http://DEVICE_ADDRESS:8765/wake
```

The API is plain HTTP, so anyone sniffing the same network can read the token. Only use it on a network you trust.

## Update

Run the [install](#install) command again. To choose a version, set `NAIA_VERSION`. If you run it as a service, copy
the program too. Use `install`, because `cp` is refused while the program runs:

```sh
sudo install -m 755 ~/.local/bin/naia-wake-cli /usr/local/bin/naia-wake-cli
sudo systemctl restart naia-wake-cli
```

## Troubleshooting

| Symptom | Cause and fix |
|---|---|
| `naia-wake-cli: command not found` | `~/.local/bin` is not in your `PATH`. Follow the hint printed by the install script |
| `arecord not found` | Install the `alsa-utils` package |
| Linux: `arecord stopped, trying again` keeps appearing | The microphone name is wrong or another program is using it. Check `naia-wake-cli devices` |
| macOS: `complete silence` or `microphone permission denied` | Allow your terminal app; see [macOS microphone permission](#macos-microphone-permission) |
| macOS refuses a binary downloaded with a browser | Install it with the `curl` command above, or run `xattr -d com.apple.quarantine FILE` |
| The wake phrase is not detected | Record a WAV file and test it with `naia-wake-cli wav`. If the score is low, move the microphone closer or use `--sensitivity high`. Replace a `hw:...` device with `plughw:...` |
| `NAIA_HTTP_TOKEN must be set` | The API is open to the network without a token |
| It triggers too often | Use `normal`, or a higher threshold such as `--sensitivity 0.85` |

The [main README](../../README.md) explains scores, accuracy, limits, and the licence.
