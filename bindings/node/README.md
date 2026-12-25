# NAIA Wake for Node.js and Bun

Detects the wake phrase "Hi/Halo NAIA" in an audio stream, in Node.js 20 or later, or in Bun. It needs no internet, has
no dependencies, and compiles nothing when you install it: the engine is the same WASM file as in the Go package, so one
package runs on x64 and ARM.

## Install

```sh
npm install git+https://github.com/ABA-Developer/naia-wake-sdk.git#node-v1.3.0
```

```sh
bun add git+https://github.com/ABA-Developer/naia-wake-sdk.git#node-v1.3.0
```

The `node-v...` tag contains only this package, about 6 MB. To install without internet access, pack it once and keep
the file in your project. With npm, use `npm install` instead of `bun add`:

```sh
npm pack git+https://github.com/ABA-Developer/naia-wake-sdk.git#node-v1.3.0
bun add ./naia-wake-*.tgz
```

## Quick start

Save as `listen.mjs`:

```js
import { Engine } from 'naia-wake';

const engine = await Engine.load(); // once per process
const detector = engine.createDetector(); // one per audio stream

for await (const pcm of process.stdin) { // mono PCM16, in chunks of any size
  for (const { atMs, score } of detector.push(pcm, 16_000)) {
    console.log(`NAIA called at ${atMs / 1000} seconds, score ${Math.round(score * 100)}%`);
  }
}
detector.close();
```

Then send any recording through ffmpeg. `apad` adds one second of silence, so that a wake phrase at the end of the
recording is not held back:

```sh
ffmpeg -loglevel error -i recording.wav -af apad=pad_dur=1 -f s16le -ac 1 -ar 16000 - | node listen.mjs
```

### Running ffmpeg from Node

This works for files, URLs, and RTSP. ffmpeg converts every format to 16 kHz mono PCM16.

```js
import { spawn } from 'node:child_process';
import { Engine } from 'naia-wake';

const engine = await Engine.load();
const detector = engine.createDetector({ sensitivity: 'high' });
const input = ['-loglevel', 'error', '-i', process.argv[2], '-af', 'apad=pad_dur=1'];
const output = ['-f', 's16le', '-ac', '1', '-ar', '16000', '-'];
const ffmpeg = spawn('ffmpeg', [...input, ...output], { stdio: ['ignore', 'pipe', 'inherit'] });
for await (const pcm of ffmpeg.stdout) {
  for (const hit of detector.push(pcm, 16_000)) console.log(hit);
}
detector.close();
```

### CommonJS

This package is an ES module. In Node 20.19, 22.12, and later, plain `require` works:

```js
const { Engine } = require('naia-wake');

Engine.load().then((engine) => {
  const detector = engine.createDetector();
  console.log(detector.push(new Int16Array(16_000), 16_000));
  detector.close();
});
```

In earlier versions, or if TypeScript reports error TS1479, use `const { Engine } = await import('naia-wake')` inside an
`async` function.

## API

| Function | Purpose |
|---|---|
| `await Engine.load()` | Prepares the engine and the model. Once per process or per worker is enough |
| `engine.createDetector(config?)` | A detector for one audio stream |
| `detector.push(audio, sampleRate)` | Sends mono audio and returns the new detections: `[{ atMs, score }]` |
| `detector.takePeak()` | The highest score since the last call, for meters and logs |
| `detector.reset()` | Starts over, for when the audio stream was interrupted |
| `detector.close()` | Frees the memory. Safe to call more than once |

`atMs` is the position in the audio stream, counted from the first sample. `score` is 0 to 1.

| `config` | Default | Meaning |
|---|---|---|
| `sensitivity` | `'normal'` | `'normal'`, `'high'`, or your own score threshold above 0 and up to 1 |
| `cooldownMs` | `1500` | Minimum gap between detections, 0 to 3,600,000 |

| `audio` type | Read as |
|---|---|
| `Buffer`, `Uint8Array` | 16-bit little-endian PCM. A chunk may end in the middle of a sample |
| `Int16Array` | 16-bit PCM |
| `Float32Array` | Floats from -1 to 1, for example from Web Audio |

## Errors

Every error is a `NaiaWakeError`. Tell them apart by `error.code`:

| `code` | Cause | What to do |
|---|---|---|
| `INVALID_ARGUMENT` | An option or the audio type is wrong | Fix the value |
| `UNSUPPORTED_SAMPLE_RATE` | The rate is not a whole number from 8,000 to 192,000 Hz | Fix the rate |
| `SAMPLES_OUT_OF_RANGE` | PCM16 was sent as a `Float32Array` without dividing by 32768 | Send it as an `Int16Array` or `Buffer` |
| `CLOSED` | The detector is closed | Create a new one |
| `INVALID_MODEL`, `UNSUPPORTED_MODEL_VERSION` | A file in the package is corrupt | Reinstall the package |
| `INTERNAL` | The engine failed, or the CPU is big-endian | Call `Engine.load()` again and recreate all its detectors |

After any of the first three errors the detector still works, and rejected audio is never partly processed.

## Capacity

- One stream uses about 19 ms of CPU per second of audio on an Intel i5-1334U. **Plan for 10 to 15 streams per
  thread**: when all cores are busy, the load can rise 2 to 3 times.
- One `Engine` takes about 20 MB, plus about 0.6 MB per detector. WASM memory can be reused after `close()`, but it
  never shrinks.
- `push` is synchronous and blocks the event loop while it runs. That is only a few milliseconds for a live stream, but
  an hour of audio in one call blocks it for more than a minute. Send one second at a time, or use a worker.

### Many streams

If one thread is not enough, or if your server also handles HTTP, move detection to `worker_threads`. Each worker has
one `Engine` and handles many streams. `worker.mjs`:

```js
import { parentPort } from 'node:worker_threads';
import { Engine } from 'naia-wake';

const engine = await Engine.load();
const detectors = new Map();

parentPort.on('message', ({ id, pcm }) => {
  if (!pcm) { // the stream has ended
    detectors.get(id)?.close();
    detectors.delete(id);
    parentPort.postMessage({ id, done: true });
    return;
  }
  if (!detectors.has(id)) detectors.set(id, engine.createDetector());
  const hits = detectors.get(id).push(pcm, 16_000);
  if (hits.length) parentPort.postMessage({ id, hits });
});
```

`meeting.mjs`, started with `node meeting.mjs first.wav second.wav third.wav`:

```js
import { spawn } from 'node:child_process';
import { Worker } from 'node:worker_threads';

const files = process.argv.slice(2);
const workers = Array.from({ length: 2 }, () => new Worker(new URL('./worker.mjs', import.meta.url)));
let open = files.length;

for (const worker of workers) {
  worker.on('message', ({ id, hits, done }) => {
    if (hits) console.log(id, hits);
    if (done && --open === 0) for (const w of workers) w.terminate();
  });
}

files.forEach(async (id, i) => {
  const worker = workers[i % workers.length]; // a stream always goes to the same worker
  const input = ['-loglevel', 'error', '-i', id, '-af', 'apad=pad_dur=1'];
  const output = ['-f', 's16le', '-ac', '1', '-ar', '16000', '-'];
  const ffmpeg = spawn('ffmpeg', [...input, ...output], { stdio: ['ignore', 'pipe', 'inherit'] });
  for await (const pcm of ffmpeg.stdout) worker.postMessage({ id, pcm });
  worker.postMessage({ id });
});
```

If a worker cannot keep up, messages pile up in memory. Limit the queue for live streams.

## Things to know

- Send audio **continuously, including during silence**, and in order. Give each stream its own detector, and do not mix
  several people into one.
- When the audio stops, for example because a participant mutes the microphone, send one second of zeros:
  `detector.push(new Int16Array(16_000), 16_000)`. Otherwise their last wake phrase may be held back.
- Mix stereo audio down to mono first. This package does not open the microphone.
- If a client chooses the sample rate, allow only 8,000, 16,000, 24,000, 32,000, 44,100, and 48,000 Hz. An unusual rate
  can take 10 MB per detector.
- Call `close()`. A detector that is never closed is freed only when the garbage collector gets to it, and the garbage
  collector cannot see WASM memory.
- This package reads the WASM file and the model next to it, so **do not bundle it**. Mark it as external, for example
  with `esbuild --external:naia-wake` or `bun build --external naia-wake`.
- For Node.js and Bun only, not for browsers.

The [main README](../../README.md) explains the score, accuracy, and limits.

## Licence

Source-available under [PolyForm Noncommercial 1.0.0](../../LICENSE.md). Commercial use needs written permission from
Nusapala Berkah Autonomous, and part of the voices behind the model come from non-commercial data; see
[Licence](../../README.md#licence).
