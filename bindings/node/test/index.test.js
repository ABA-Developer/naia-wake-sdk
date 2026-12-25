import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { test } from 'node:test';
import { setTimeout as sleep } from 'node:timers/promises';
import { setFlagsFromString } from 'node:v8';
import { runInNewContext } from 'node:vm';

import { Detector, Engine, NaiaWakeError } from 'naia-wake';

const CLIPS = new URL('../../../testdata/clips/', import.meta.url);
const engine = await Engine.load();

/** PCM16 with 0.5 seconds of silence before it and 1.6 seconds after it, as from a microphone. */
function readClip(path) {
  const wav = readFileSync(new URL(path, CLIPS));
  const rate = wav.readUInt32LE(24);
  let at = 12;
  while (wav.toString('latin1', at, at + 4) !== 'data') at += 8 + wav.readUInt32LE(at + 4);
  const pcm = wav.subarray(at + 8, at + 8 + wav.readUInt32LE(at + 4));
  const silence = (seconds) => Buffer.alloc(Math.floor(rate * seconds) * 2);
  return { rate, pcm: Buffer.concat([silence(0.5), pcm, silence(1.6)]) };
}

function detect(clip, size = 3200, config) {
  const detector = engine.createDetector(config);
  const hits = [];
  for (let at = 0; at < clip.pcm.length; at += size) {
    hits.push(...detector.push(clip.pcm.subarray(at, at + size), clip.rate));
  }
  detector.close();
  return hits;
}

const samples = ({ pcm }) => new Int16Array(new Uint8Array(pcm).buffer);
const wake = readClip('wake/01_halo-naia_l1.wav');
const code = (want) => (error) => error instanceof NaiaWakeError && error.code === want;

test('40 clips one by one', { timeout: 60_000 }, () => { // Bun's default is only 5 seconds
  let count = 0;
  for (const [folder, want] of [['wake', 1], ['other', 0]]) {
    for (const file of readdirSync(new URL(folder, CLIPS))) {
      const hits = detect(readClip(`${folder}/${file}`));
      assert.equal(hits.length, want, file);
      for (const { score } of hits) assert.ok(score > 0.7 && score <= 1);
      count++;
    }
  }
  assert.equal(count, 40);
});

test('results do not depend on the chunk size or the audio type', () => {
  const want = detect(wake);
  assert.equal(want.length, 1);
  for (const size of [1, 1021, 1e7]) assert.deepEqual(detect(wake, size), want);
  const pcm = samples(wake);
  assert.deepEqual(engine.createDetector().push(pcm, wake.rate), want);
  assert.deepEqual(engine.createDetector().push(Float32Array.from(pcm, (v) => v / 32768), wake.rate), want);
  const foreign = runInNewContext('Int16Array').from(pcm); // as in Jest
  assert.deepEqual(engine.createDetector().push(foreign, wake.rate), want);
});

test('detectors do not affect each other', () => {
  const want = detect(wake);
  const pair = [engine.createDetector(), engine.createDetector()];
  const hits = [[], []];
  const quiet = Buffer.alloc(3200);
  for (let at = 0; at < wake.pcm.length; at += 3200) {
    hits[0].push(...pair[0].push(wake.pcm.subarray(at, at + 3200), wake.rate));
    hits[1].push(...pair[1].push(quiet, wake.rate));
  }
  assert.deepEqual(hits, [want, []]);
});

test('engine memory that grows between pushes', () => {
  const want = detect(wake);
  const detector = engine.createDetector();
  const half = Math.floor(wake.pcm.length / 4) * 2;
  const hits = detector.push(wake.pcm.subarray(0, half), wake.rate);
  // An unusual rate allocates a 10 MB table, so every view of the old memory becomes invalid.
  assert.deepEqual(engine.createDetector().push(new Int16Array(1000), 191_999), []);
  hits.push(...detector.push(wake.pcm.subarray(half), wake.rate));
  assert.deepEqual(hits, want);
});

test('an engine that has stopped', async () => {
  const broken = await Engine.load();
  const detector = broken.createDetector();
  for (let i = 0; i < 5; i++) broken.createDetector(); // left open on purpose
  assert.throws(() => broken._call('naia_detector_free', 0xfffffff0), code('INTERNAL')); // trap
  assert.throws(() => detector.push(wake.pcm, wake.rate), code('INTERNAL'));
  assert.throws(() => broken.createDetector(), code('INTERNAL'));
  detector.close();
  // A detector that was never closed must not end the process when it is collected.
  let collect = globalThis.Bun?.gc;
  if (!collect) {
    setFlagsFromString('--expose-gc');
    collect = runInNewContext('gc');
  }
  for (let i = 0; i < 3; i++) {
    collect(true);
    await sleep(10);
  }
  assert.equal(detect(wake).length, 1, 'other engines are not affected');
});

test('reset, peak, and cooldown', () => {
  const detector = engine.createDetector();
  const first = detector.push(wake.pcm, wake.rate);
  assert.ok(detector.takePeak() > 0.7);
  assert.equal(detector.takePeak(), 0);
  detector.push(Buffer.alloc(1), wake.rate);
  detector.reset();
  assert.deepEqual(detector.push(wake.pcm, wake.rate), first);

  const twice = { rate: wake.rate, pcm: Buffer.concat([wake.pcm, wake.pcm]) };
  assert.equal(detect(twice).length, 2);
  assert.equal(detect(twice, 3200, { cooldownMs: 60_000 }).length, 1);
});

test('sensitivity', () => {
  const [normal, high, low] = ['normal', 'high', 0.01].map((sensitivity) => detect(wake, 3200, { sensitivity })[0]);
  assert.ok(high.atMs <= normal.atMs);
  assert.ok(low.atMs <= high.atMs);
});

test('errors', () => {
  for (const sensitivity of ['sensitive', 'constructor', 0, 1.1, NaN, null]) {
    assert.throws(() => engine.createDetector({ sensitivity }), code('INVALID_ARGUMENT'));
  }
  for (const cooldownMs of [-1, NaN, Infinity, null, '5']) {
    assert.throws(() => engine.createDetector({ cooldownMs }), code('INVALID_ARGUMENT'));
  }
  engine.createDetector(null).close(); // same as no config
  const detector = engine.createDetector();
  for (const rate of [7999, 192_001, undefined, 16000.5]) {
    assert.throws(() => detector.push(wake.pcm, rate), code('UNSUPPORTED_SAMPLE_RATE'));
  }
  assert.throws(() => detector.push([0, 0], 16_000), code('INVALID_ARGUMENT'));
  const wrong = Float32Array.from(samples(wake), (v) => v / 32768).with(-1, 300);
  assert.throws(() => detector.push(wrong, wake.rate), code('SAMPLES_OUT_OF_RANGE'));
  assert.equal(detector.takePeak(), 0, 'rejected audio is not partly processed');
  assert.equal(detector.push(wake.pcm, wake.rate).length, 1, 'still works after an error');
  detector.close();
  detector.close();
  assert.throws(() => detector.push(wake.pcm, wake.rate), code('CLOSED'));
  assert.throws(() => new Engine(), code('INVALID_ARGUMENT'));
  assert.throws(() => new Detector(), code('INVALID_ARGUMENT'));
});
