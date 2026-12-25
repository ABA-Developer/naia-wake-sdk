import 'dart:async';
import 'dart:collection';
import 'dart:ffi';
import 'dart:isolate';
import 'dart:math';
import 'dart:typed_data';

import 'package:ffi/ffi.dart';

import 'bindings.dart';
import 'types.dart';

/// The first message for [runWorker].
typedef WorkerConfig = ({
  SendPort events,
  Uint8List model,
  int sensitivity,
  double threshold,
  int cooldownMs,
});

/// A PCM16 chunk with its sample rate.
typedef AudioChunk = (TransferableTypedData bytes, int sampleRate);

/// Commands other than audio.
enum WorkerCommand {
  /// Start over once the queued audio has been processed.
  reset,

  /// Drop the queue, free the native memory, then exit.
  stop,
}

/// The reply once [WorkerCommand.reset] is done.
const workerResetDone = 'reset';

/// 100 ms at 48 kHz: small enough that `stop` does not wait long.
const _bufferBytes = 9600;

/// Entry point of the isolate. Sends a [SendPort] when ready or a
/// [NaiaWakeException] on failure, then [WakeDetection], [NaiaWakeException],
/// and [workerResetDone].
void runWorker(WorkerConfig config) {
  final Pointer<NaiaDetector> detector;
  try {
    detector = _createDetector(config);
  } on NaiaWakeException catch (e) {
    config.events.send(e);
    return;
  }
  _Worker(detector, config.events);
}

Pointer<NaiaDetector> _createDetector(WorkerConfig config) => using((arena) {
  final bytes = arena<Uint8>(config.model.length);
  bytes.asTypedList(config.model.length).setAll(0, config.model);
  final error = arena<Int32>();
  final model = modelNew(bytes, config.model.length, error);
  if (model == nullptr) throw _exception(error.value);
  final detector = detectorNew(
    model,
    config.sensitivity,
    config.threshold,
    config.cooldownMs,
  );
  // The detector keeps its own reference to the model.
  modelFree(model);
  if (detector == nullptr) throw _exception(-99);
  return detector;
});

NaiaWakeException _exception(int code, [int? sampleRate]) => switch (code) {
  -2 => NaiaWakeException(
    NaiaWakeError.unsupportedSampleRate,
    'unsupported sample rate: $sampleRate Hz (must be 8000 to 192000)',
  ),
  -4 => const NaiaWakeException(
    NaiaWakeError.invalidModel,
    'the model file is corrupt or is not a NAIA Wake model',
  ),
  -5 => const NaiaWakeException(
    NaiaWakeError.unsupportedModelVersion,
    'the model was made for a different SDK version',
  ),
  _ => NaiaWakeException(NaiaWakeError.internal, 'native error code $code'),
};

// Hot restart ends the isolate without `stop`; without this, native memory
// would leak.
final _finalizer = NativeFinalizer(
  Native.addressOf<NativeFunction<Void Function(Pointer<NaiaDetector>)>>(
    detectorFree,
  ).cast(),
);

class _Worker implements Finalizable {
  _Worker(this._detector, this._events) {
    _finalizer.attach(this, _detector.cast(), detach: this);
    _commands.handler = _onMessage;
    _events.send(_commands.sendPort);
  }

  final Pointer<NaiaDetector> _detector;
  final SendPort _events;
  final _commands = RawReceivePort();
  final _buffer = malloc<Uint8>(_bufferBytes);
  final _detection = malloc<NaiaDetection>();

  /// Holds [AudioChunk] and [WorkerCommand.reset].
  final _queue = Queue<Object>();
  Uint8List _chunk = Uint8List(0);
  int _chunkRate = 0;
  int _chunkRead = 0;

  /// Bytes in [_buffer] not processed yet: 1 if the previous chunk was odd.
  int _buffered = 0;
  Timer? _next;

  void _onMessage(Object message) {
    if (message == WorkerCommand.stop) {
      _dispose();
      return;
    }
    _queue.add(message);
    _schedule();
  }

  // A timer instead of a loop, so that `stop` is read between steps.
  void _schedule() => _next ??= Timer(Duration.zero, _step);

  void _step() {
    _next = null;
    if (_chunkRead < _chunk.length) {
      _push();
    } else if (_queue.isNotEmpty) {
      switch (_queue.removeFirst()) {
        case (final TransferableTypedData bytes, final int sampleRate):
          _chunk = bytes.materialize().asUint8List();
          _chunkRate = sampleRate;
          _chunkRead = 0;
        default:
          detectorReset(_detector);
          _buffered = 0;
          _events.send(workerResetDone);
      }
    }
    if (_chunkRead < _chunk.length || _queue.isNotEmpty) _schedule();
  }

  void _push() {
    final buffer = _buffer.asTypedList(_bufferBytes);
    final take = min(_bufferBytes - _buffered, _chunk.length - _chunkRead);
    buffer.setRange(_buffered, _buffered + take, _chunk, _chunkRead);
    _chunkRead += take;
    _buffered += take;

    final pending = detectorPushI16(
      _detector,
      _buffer.cast(),
      _buffered ~/ 2,
      _chunkRate,
    );
    if (_buffered.isOdd) buffer[0] = buffer[_buffered - 1];
    _buffered %= 2;

    if (pending < 0) {
      _events.send(_exception(pending, _chunkRate));
      return;
    }
    while (detectorNext(_detector, _detection) == 1) {
      _events.send(
        WakeDetection(
          at: Duration(milliseconds: _detection.ref.atMs),
          score: _detection.ref.score,
        ),
      );
    }
  }

  void _dispose() {
    _next?.cancel();
    _commands.close();
    _finalizer.detach(this);
    detectorFree(_detector);
    malloc.free(_buffer);
    malloc.free(_detection);
  }
}
