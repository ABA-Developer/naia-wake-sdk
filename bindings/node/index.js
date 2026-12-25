// Node.js and Bun package: the same WASM engine as the Go package, without dependencies.
import { readFile } from 'node:fs/promises';
import { endianness } from 'node:os';

const WASM = new URL('../go/naia_wake.wasm', import.meta.url);
const MODEL = new URL('../../models/naia-wake.naia', import.meta.url);

const CODES = {
  '-1': ['INVALID_ARGUMENT', 'invalid argument'],
  '-2': ['UNSUPPORTED_SAMPLE_RATE', 'sample rate must be 8000 to 192000 Hz'],
  '-3': ['SAMPLES_OUT_OF_RANGE', 'float samples must be -1 to 1; send PCM16 as an Int16Array or Buffer'],
  '-4': ['INVALID_MODEL', 'the model file is corrupt'],
  '-5': ['UNSUPPORTED_MODEL_VERSION', 'unsupported model version'],
};
const SENSITIVITY = new Map([['normal', 0], ['high', 1]]);
const MAX_AMPLITUDE = 8; // same as MAX_AMPLITUDE in crates/naia-wake/src/detector.rs
const CHUNK = 32_768; // bytes; large chunks are sent in parts so that WASM memory does not balloon

export class NaiaWakeError extends Error {
  constructor(code, message) {
    super(message);
    this.name = 'NaiaWakeError';
    this.code = code;
  }
}

const failure = (code) => new NaiaWakeError(...(CODES[code] ?? ['INTERNAL', `internal engine error (${code})`]));
const invalid = (message) => new NaiaWakeError('INVALID_ARGUMENT', message);

/** The engine and the model. One per process or per worker is enough. */
export class Engine {
  #wasm;
  #model;
  #scratch;
  #broken = false;
  // A detector that was never closed is still freed once nothing uses it.
  #lost = new FinalizationRegistry((pointer) => this.#release(pointer));

  constructor(key, wasm) {
    if (key !== WASM) throw invalid('use `await Engine.load()`');
    this.#wasm = wasm;
    this.#scratch = wasm.naia_alloc(CHUNK);
  }

  static async load() {
    // WASM memory is always little-endian, while Int16Array and Float32Array follow the CPU.
    if (endianness() !== 'LE') throw new NaiaWakeError('INTERNAL', 'big-endian CPUs are not supported');
    const [code, model] = await Promise.all([readFile(WASM), readFile(MODEL)]);
    const { instance } = await WebAssembly.instantiate(code, {});
    const engine = new Engine(WASM, instance.exports);
    engine.#loadModel(model);
    return engine;
  }

  /** A detector for one audio stream. */
  createDetector(config) {
    const { sensitivity = 'normal', cooldownMs = 1500 } = config ?? {};
    let mode = SENSITIVITY.get(sensitivity);
    if (typeof sensitivity === 'number' && sensitivity > 0 && sensitivity <= 1) mode = 2;
    if (mode === undefined) throw invalid("sensitivity must be 'normal', 'high', or a number above 0 and up to 1");
    if (!(typeof cooldownMs === 'number' && cooldownMs >= 0 && cooldownMs <= 3_600_000)) {
      throw invalid('cooldownMs must be 0 to 3600000');
    }
    const threshold = mode === 2 ? sensitivity : 0;
    const pointer = this._call('naia_detector_new', this.#model, mode, threshold, Math.round(cooldownMs));
    if (!pointer) throw failure(-1);
    const detector = new Detector(WASM, this, pointer);
    this.#lost.register(detector, pointer, detector);
    return detector;
  }

  #loadModel(model) {
    const wasm = this.#wasm;
    const bytes = wasm.naia_alloc(model.length);
    new Uint8Array(wasm.memory.buffer, bytes, model.length).set(model);
    this.#model = this._call('naia_model_new', bytes, model.length, this.#scratch);
    const code = new DataView(wasm.memory.buffer).getInt32(this.#scratch, true);
    wasm.naia_dealloc(bytes, model.length);
    if (!this.#model) throw failure(code);
  }

  /** @internal */
  _call(name, ...args) {
    if (this.#broken) throw new NaiaWakeError('INTERNAL', 'the engine has stopped; load it again with Engine.load()');
    try {
      return this.#wasm[name](...args);
    } catch (cause) {
      // After a trap, WASM memory can no longer be trusted.
      this.#broken = true;
      const error = new NaiaWakeError('INTERNAL', 'the engine stopped because of an internal error');
      error.cause = cause;
      throw error;
    }
  }

  /** @internal */
  _push(pointer, name, bytes, sampleSize, sampleRate) {
    const detections = [];
    let at = 0;
    do {
      const part = bytes.subarray(at, at + CHUNK);
      new Uint8Array(this.#wasm.memory.buffer, this.#scratch, part.length).set(part);
      const waiting = this._call(name, pointer, this.#scratch, part.length / sampleSize, sampleRate);
      if (waiting < 0) throw failure(waiting);
      while (this._call('naia_detector_next', pointer, this.#scratch) === 1) {
        const view = new DataView(this.#wasm.memory.buffer, this.#scratch, 16);
        detections.push({ atMs: Number(view.getBigUint64(0, true)), score: view.getFloat32(8, true) });
      }
      at += CHUNK;
    } while (at < bytes.length);
    return detections;
  }

  /** @internal */
  _free(detector, pointer) {
    this.#lost.unregister(detector);
    this.#release(pointer);
  }

  #release(pointer) {
    try {
      this._call('naia_detector_free', pointer);
    } catch {
      // The engine has stopped, and push() reports that. An error from FinalizationRegistry would end the process.
    }
  }
}

export class Detector {
  #engine;
  #pointer;
  #odd = null; // the leftover byte if a pipe cuts a sample in half

  constructor(key, engine, pointer) {
    if (key !== WASM) throw invalid('use `engine.createDetector()`');
    this.#engine = engine;
    this.#pointer = pointer;
  }

  /** Sends mono audio and returns the new detections. */
  push(audio, sampleRate) {
    const pointer = this.#open();
    if (!(Number.isInteger(sampleRate) && sampleRate >= 8000 && sampleRate <= 192_000)) throw failure(-2);
    // Not instanceof, because Jest and the vm module have their own Int16Array and Uint8Array.
    const type = ArrayBuffer.isView(audio) ? audio[Symbol.toStringTag] : '';
    if (!['Int16Array', 'Float32Array', 'Uint8Array'].includes(type)) {
      throw invalid('audio must be an Int16Array, a Float32Array, or a Buffer of little-endian PCM16');
    }
    const bytes = new Uint8Array(audio.buffer, audio.byteOffset, audio.byteLength);
    if (type === 'Float32Array') {
      // Checked in full up front, so that bad audio is never partly processed.
      if (audio.some((v) => Math.abs(v) > MAX_AMPLITUDE)) throw failure(-3);
      return this.#engine._push(pointer, 'naia_detector_push_f32', bytes, 4, sampleRate);
    }
    const pcm = type === 'Uint8Array' ? this.#whole(bytes) : bytes;
    return this.#engine._push(pointer, 'naia_detector_push_i16', pcm, 2, sampleRate);
  }

  /** The highest score since the last call, for meters and logs. */
  takePeak() {
    return this.#engine._call('naia_detector_take_peak', this.#open());
  }

  /** Starts over, for when the audio stream was interrupted. */
  reset() {
    this.#engine._call('naia_detector_reset', this.#open());
    this.#odd = null;
  }

  /** Frees the memory. Safe to call more than once. */
  close() {
    if (this.#pointer) this.#engine._free(this, this.#pointer);
    this.#pointer = 0;
  }

  #open() {
    if (!this.#pointer) throw new NaiaWakeError('CLOSED', 'the detector is closed');
    return this.#pointer;
  }

  #whole(bytes) {
    if (this.#odd !== null) {
      const joined = new Uint8Array(bytes.length + 1);
      joined[0] = this.#odd;
      joined.set(bytes, 1);
      bytes = joined;
    }
    const even = bytes.length & ~1;
    this.#odd = even < bytes.length ? bytes[even] : null;
    return bytes.subarray(0, even);
  }
}
