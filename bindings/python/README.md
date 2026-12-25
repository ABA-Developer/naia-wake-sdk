# NAIA Wake for Python

Detects the wake phrase "Hi/Halo NAIA" in an audio stream, without internet. Requires Python 3.9 or later. It has no
dependencies and compiles nothing when you install it.

| | x64 | arm64 | armv7 |
|---|---|---|---|
| Linux (glibc 2.17 or later) | yes | yes | yes |
| macOS 11 or later | not tested | yes | |

Alpine (musl) and Windows are not supported yet. On Windows use WSL, and in Docker use a `slim` image, not `alpine`.

## Install

```sh
uv add "naia-wake @ git+https://github.com/ABA-Developer/naia-wake-sdk.git@v1.3.0#subdirectory=bindings/python"
```

```sh
pip install "naia-wake @ git+https://github.com/ABA-Developer/naia-wake-sdk.git@v1.3.0#subdirectory=bindings/python"
```

To install without internet access, build a wheel once, keep it in your project, and install that file. One wheel works
on every platform above.

```sh
pip wheel --no-deps \
  "naia-wake @ git+https://github.com/ABA-Developer/naia-wake-sdk.git@v1.3.0#subdirectory=bindings/python"
pip install ./naia_wake-*.whl
```

## Quick start

Save as `listen.py`:

```python
import sys

from naia_wake import Detector

with Detector() as detector:  # one per audio stream
    while pcm := sys.stdin.buffer.read(3200):  # mono PCM16, in chunks of any size
        for hit in detector.push(pcm, 16_000):
            print(f"NAIA called at {hit.at:.2f} seconds, score {hit.score:.0%}", flush=True)
```

Then send any recording through ffmpeg. `apad` adds one second of silence, so that a wake phrase at the end of the
recording is not held back:

```sh
ffmpeg -loglevel error -i recording.wav -af apad=pad_dur=1 -f s16le -ac 1 -ar 16000 - | python listen.py
```

### Running ffmpeg from Python

This works for files, URLs, and RTSP. ffmpeg converts every format to 16 kHz mono PCM16.

```python
import subprocess
import sys

from naia_wake import Detector

command = ["ffmpeg", "-loglevel", "error", "-i", sys.argv[1], "-af", "apad=pad_dur=1"]
command += ["-f", "s16le", "-ac", "1", "-ar", "16000", "-"]
with subprocess.Popen(command, stdout=subprocess.PIPE) as ffmpeg, Detector(sensitivity="high") as detector:
    while pcm := ffmpeg.stdout.read(3200):
        for hit in detector.push(pcm, 16_000):
            print(hit)
```

### NumPy

One-dimensional `int16` and `float32` arrays are accepted directly, including one channel of a stereo array.

```python
import numpy as np

from naia_wake import Detector

stereo = np.zeros((48_000, 2), dtype=np.float32)
with Detector() as detector:
    detector.push(stereo[:, 0], 48_000)  # left channel only
    detector.push(stereo.mean(axis=1), 48_000)  # mixed down to mono
```

## API

| Function | Purpose |
|---|---|
| `Detector(sensitivity="normal", cooldown=1.5)` | A detector for one audio stream. Works with `with` |
| `detector.push(audio, sample_rate)` | Sends mono audio and returns the new detections: `[Detection(at, score)]` |
| `detector.take_peak()` | The highest score since the last call, for meters and logs |
| `detector.reset()` | Starts over, for when the audio stream was interrupted |
| `detector.close()` | Frees the memory. Safe to call more than once |

`at` is the position in the audio stream in seconds, counted from the first sample. `score` is 0 to 1.

| Option | Default | Meaning |
|---|---|---|
| `sensitivity` | `"normal"` | `"normal"`, `"high"`, or your own score threshold above 0 and up to 1 |
| `cooldown` | `1.5` | Minimum gap between detections, 0 to 3600 seconds |

| `audio` type | Read as |
|---|---|
| `bytes`, `bytearray`, `memoryview` | 16-bit little-endian PCM. A chunk may end in the middle of a sample |
| `int16` array (NumPy, `array.array("h")`) | 16-bit PCM |
| `float32` array (NumPy, `array.array("f")`) | Floats from -1 to 1 |

## Errors

| Error | Cause | What to do |
|---|---|---|
| `NaiaWakeError` (a `ValueError`) | An option, the sample rate, or the array type is wrong, or the detector is closed | Read the message |
| `TypeError` | `audio` is not a buffer, for example a `list` | Convert it to `bytes` or an array |
| `ImportError` when creating a `Detector` | The platform is not supported, or a package file is corrupt | See the platform table above |

After audio is rejected the detector still works, and that audio is never partly processed.

## Capacity

- One stream uses about 8.5 ms of CPU per second of audio on an Intel i5-1334U. **Plan for 20 to 30 streams per core**:
  when all cores are busy, the load can rise 2 to 3 times.
- The model takes about 13 MB and is loaded once per process, when the first detector is created. Each detector adds
  about 1 MB.
- For a live stream, `push` takes a few milliseconds. An hour of audio in one call takes about half a minute and cannot
  be stopped with Ctrl-C, so send it in chunks as in the examples.

### Many streams

The engine releases the GIL while it runs, so ordinary threads really do run in parallel. Save as `meeting.py`, then run
`python meeting.py first.wav second.wav third.wav`:

```python
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor

from naia_wake import Detector


def listen(path):
    command = ["ffmpeg", "-loglevel", "error", "-i", path, "-af", "apad=pad_dur=1"]
    command += ["-f", "s16le", "-ac", "1", "-ar", "16000", "-"]
    with subprocess.Popen(command, stdout=subprocess.PIPE) as ffmpeg, Detector() as detector:
        while pcm := ffmpeg.stdout.read(3200):
            for hit in detector.push(pcm, 16_000):
                print(path, hit, flush=True)


files = sys.argv[1:]
with ThreadPoolExecutor(len(files)) as pool:
    list(pool.map(listen, files))
```

With `asyncio`, use `hits = await asyncio.to_thread(detector.push, pcm, 16_000)` so that the event loop is not blocked.

It is safe to call one detector from several threads, but the calls take turns and the order of the audio is then
undefined. Use one detector per stream.

## Things to know

- Send audio **continuously, including during silence**, and in order. Give each stream its own detector, and do not mix
  several people into one.
- When the audio stops, for example because a participant mutes the microphone, send one second of zeros:
  `detector.push(bytes(32_000), 16_000)`. Otherwise their last wake phrase may be held back.
- This package does not open the microphone.
- If a client chooses the sample rate, allow only 8,000, 16,000, 24,000, 32,000, 44,100, and 48,000 Hz. An unusual rate
  can take 10 MB per detector.
- With `os.fork`, or `multiprocessing` with the `fork` method, create the detector **in the child process**. A detector
  that another thread is using at the moment of the fork will hang in the child.

The [main README](../../README.md) explains the score, accuracy, and limits.

## Licence

Source-available under [PolyForm Noncommercial 1.0.0](../../LICENSE.md). Commercial use needs written permission from
Nusapala Berkah Autonomous, and part of the voices behind the model come from non-commercial data; see
[Licence](../../README.md#licence).
