import 'dart:async';
import 'dart:collection';
import 'dart:isolate';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';

import 'types.dart';
import 'worker.dart';

/// A detector for one audio stream.
///
/// It runs in its own isolate. Call [stop] when you are done.
class NaiaWake {
  NaiaWake._(this._events);

  /// Loads the model and prepares the detector.
  ///
  /// [cooldown] is the minimum gap between detections, so that one wake phrase
  /// is not counted twice. Throws [NaiaWakeException] if the model cannot be
  /// loaded.
  static Future<NaiaWake> start({
    WakeSensitivity sensitivity = WakeSensitivity.normal,
    Duration cooldown = const Duration(milliseconds: 1500),
  }) async {
    final model = await rootBundle.load(
      'packages/naia_wake/assets/naia-wake.naia',
    );
    return startWithModel(
      Uint8List.sublistView(model),
      sensitivity: sensitivity,
      cooldown: cooldown,
    );
  }

  /// [start] with your own model bytes, for tests.
  @visibleForTesting
  static Future<NaiaWake> startWithModel(
    Uint8List model, {
    WakeSensitivity sensitivity = WakeSensitivity.normal,
    Duration cooldown = const Duration(milliseconds: 1500),
  }) async {
    final cooldownMs = cooldown.inMilliseconds;
    RangeError.checkValueInInterval(cooldownMs, 0, 0xffffffff, 'cooldown');
    final threshold = sensitivity.threshold ?? 0;
    if (!(threshold >= 0 && threshold <= 1)) {
      throw RangeError.value(threshold, 'threshold', 'must be 0 to 1');
    }

    final wake = NaiaWake._(RawReceivePort());
    wake._events.handler = wake._onEvent;
    try {
      await Isolate.spawn(
        runWorker,
        (
          events: wake._events.sendPort,
          model: model,
          sensitivity: sensitivity.level,
          threshold: threshold,
          cooldownMs: cooldownMs,
        ),
        onError: wake._events.sendPort,
        onExit: wake._events.sendPort,
        debugName: 'naia_wake',
      );
    } catch (_) {
      wake._events.close();
      rethrow;
    }
    wake._commands = await wake._ready.future;
    return wake;
  }

  final RawReceivePort _events;
  final _ready = Completer<SendPort>();
  final _detections = StreamController<WakeDetection>.broadcast();
  final _resets = Queue<Completer<void>>();
  final _exited = Completer<void>();
  late final SendPort _commands;
  bool _stopping = false;

  /// The detected wake phrases. It allows more than one listener, and it closes
  /// after [stop].
  ///
  /// Its errors are [NaiaWakeException], for example for an unsupported sample
  /// rate. Audio sent after an error is still processed.
  Stream<WakeDetection> get detections => _detections.stream;

  /// Sends mono little-endian PCM16 audio, 8,000 to 192,000 Hz.
  ///
  /// Does not wait for the audio to be processed. A chunk can have any length,
  /// including an odd number of bytes. After [stop], calls are ignored, because
  /// the microphone may still send its last chunk.
  void addPcm16(Uint8List bytes, {required int sampleRate}) {
    if (_stopping) return;
    _commands.send((TransferableTypedData.fromList([bytes]), sampleRate));
  }

  /// Starts over, for when the audio stream was interrupted.
  ///
  /// Completes after all audio sent before it has been processed.
  Future<void> reset() {
    if (_stopping) return _exited.future;
    final done = Completer<void>();
    _resets.add(done);
    _commands.send(WorkerCommand.reset);
    return done.future;
  }

  /// Stops and frees the memory. Audio still in the queue is dropped.
  ///
  /// Safe to call more than once.
  Future<void> stop() {
    if (!_stopping) {
      _stopping = true;
      _commands.send(WorkerCommand.stop);
    }
    return _exited.future;
  }

  void _onEvent(Object? event) {
    switch (event) {
      case final WakeDetection detection:
        if (!_stopping) _detections.add(detection);
      case final NaiaWakeException error:
        _fail(error);
      case workerResetDone:
        _resets.removeFirst().complete();
      case final SendPort commands:
        _ready.complete(commands);
      case [final String error, final String? _]:
        _fail(NaiaWakeException(NaiaWakeError.internal, error));
      case null:
        _onExit();
    }
  }

  void _fail(NaiaWakeException error) {
    if (!_ready.isCompleted) {
      _ready.completeError(error);
    } else if (!_stopping) {
      _detections.addError(error);
    }
  }

  void _onExit() {
    _fail(
      const NaiaWakeException(NaiaWakeError.internal, 'the isolate stopped'),
    );
    _stopping = true;
    _events.close();
    for (final reset in _resets) {
      reset.complete();
    }
    unawaited(_detections.close());
    _exited.complete();
  }
}
