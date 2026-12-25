export interface Config {
  /** `'normal'` (default), `'high'`, or your own score threshold above 0 and up to 1. */
  sensitivity?: 'normal' | 'high' | number;
  /** Minimum gap between detections, in milliseconds. Default: 1500. */
  cooldownMs?: number;
}

export interface Detection {
  /** Position in the audio stream, counted from the first sample. */
  atMs: number;
  /** 0 to 1. */
  score: number;
}

export type ErrorCode =
  | 'INVALID_ARGUMENT'
  | 'UNSUPPORTED_SAMPLE_RATE'
  | 'SAMPLES_OUT_OF_RANGE'
  | 'INVALID_MODEL'
  | 'UNSUPPORTED_MODEL_VERSION'
  | 'CLOSED'
  | 'INTERNAL';

export class NaiaWakeError extends Error {
  readonly code: ErrorCode;
}

/** The engine and the model. One per process or per worker is enough. */
export class Engine {
  private constructor();
  static load(): Promise<Engine>;
  /** A detector for one audio stream. */
  createDetector(config?: Config): Detector;
}

export class Detector {
  private constructor();
  /**
   * Sends mono audio and returns the new detections.
   * `Buffer` and `Uint8Array` are read as little-endian PCM16.
   */
  push(audio: Int16Array | Float32Array | Uint8Array, sampleRate: number): Detection[];
  /** The highest score since the last call, for meters and logs. */
  takePeak(): number;
  /** Starts over, for when the audio stream was interrupted. */
  reset(): void;
  /** Frees the memory. Safe to call more than once. */
  close(): void;
}
