import 'dart:io';
import 'dart:math';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:naia_wake/naia_wake.dart';
import 'package:naia_wake/src/bindings.dart';

import 'clips.dart';

/// Sends [pcm] in chunks of [size] bytes.
void feed(NaiaWake wake, Uint8List pcm, int sampleRate, int size) {
  for (var at = 0; at < pcm.length; at += size) {
    wake.addPcm16(
      Uint8List.sublistView(pcm, at, min(at + size, pcm.length)),
      sampleRate: sampleRate,
    );
  }
}

/// Detections for all [clips] as one stream.
Future<List<WakeDetection>> detectStream(
  List<Clip> clips, {
  int size = 3200,
  WakeSensitivity sensitivity = WakeSensitivity.normal,
}) async {
  final wake = await NaiaWake.start(sensitivity: sensitivity);
  final hits = <WakeDetection>[];
  wake.detections.listen(hits.add);
  for (final clip in clips) {
    feed(wake, clip.pcm, clip.sampleRate, size);
  }
  await wake.reset();
  await wake.stop();
  return hits;
}

Matcher sameAs(List<WakeDetection> expected) => pairwiseCompare(
  expected,
  (WakeDetection a, WakeDetection b) => a.at == b.at && a.score == b.score,
  'exactly the same as',
);

Matcher throwsWake(NaiaWakeError error) => throwsA(isWake(error));

Matcher isWake(NaiaWakeError error) =>
    isA<NaiaWakeException>().having((e) => e.error, 'error', error);

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  final clips = readClips();

  test(
    'the C ABI version matches the Dart declarations',
    () => expect(abiVersion(), 1),
  );

  test('the model asset is identical to models/', () {
    expect(
      File('assets/naia-wake.naia').readAsBytesSync(),
      File('../../models/naia-wake.naia').readAsBytesSync(),
    );
  });

  test('40 clips one by one', () async {
    expect(clips, hasLength(40));
    final wake = await NaiaWake.start();
    var count = 0;
    wake.detections.listen((d) {
      count++;
      expect(d.score, inInclusiveRange(0, 1));
    });
    for (final clip in clips) {
      count = 0;
      // A microphone always starts before anyone speaks. Without this silence,
      // a bare "NAIA" as the very first sound can trigger.
      final rate = clip.sampleRate;
      feed(wake, Uint8List(rate ~/ 2 * 2), rate, 3200);
      feed(wake, clip.pcm, rate, 3200);
      await wake.reset();
      expect(count, clip.expected, reason: clip.path);
    }
    await wake.stop();
  });

  test('one stream: 16 detections, the same for every chunk size', () async {
    final results = await Future.wait([
      detectStream(clips),
      // Odd, and larger than the native buffer.
      detectStream(clips, size: 1021),
      detectStream(clips, size: 50001),
    ]);
    final hits = results.first;
    expect(hits, hasLength(16));
    expect(results[1], sameAs(hits));
    expect(results[2], sameAs(hits));
    for (var i = 1; i < hits.length; i++) {
      expect(hits[i].at, greaterThan(hits[i - 1].at));
    }
  });

  test('one-byte chunks', () async {
    final clip = clips.firstWhere((c) => c.expected == 1);
    final whole = await detectStream([clip]);
    expect(whole, hasLength(1));
    expect(await detectStream([clip], size: 1), sameAs(whole));
  });

  test(
    'reset restarts the position at zero and drops a leftover odd byte',
    () async {
      final clip = clips.firstWhere((c) => c.expected == 1);
      final wake = await NaiaWake.start();
      final hits = <WakeDetection>[];
      wake.detections.listen(hits.add);
      feed(wake, clip.pcm, clip.sampleRate, 3200);
      wake.addPcm16(Uint8List(1), sampleRate: clip.sampleRate);
      await wake.reset();
      feed(wake, clip.pcm, clip.sampleRate, 3200);
      await wake.reset();
      await wake.stop();
      expect(hits, hasLength(2));
      expect(hits[1].at, hits[0].at);
      expect(hits[1].score, hits[0].score);
    },
  );

  test('two instances at once do not affect each other', () async {
    final positive = clips.where((c) => c.expected == 1).toList();
    final negative = clips.where((c) => c.expected == 0).toList();
    final results = await Future.wait([
      detectStream(positive),
      detectStream(negative),
    ]);
    expect(results[0], hasLength(16));
    expect(results[1], isEmpty);
  });

  test('stop partway drops the queue and is safe to repeat', () async {
    final wake = await NaiaWake.start();
    final closed = expectLater(wake.detections, emitsDone);
    // Ten minutes of audio in one chunk: takes far longer to process than the
    // time limit below.
    wake.addPcm16(Uint8List(10 * 60 * 16000 * 2), sampleRate: 16000);
    wake.addPcm16(clips.first.pcm, sampleRate: clips.first.sampleRate);
    final reset = wake.reset();
    await Future<void>.delayed(const Duration(milliseconds: 50));

    final watch = Stopwatch()..start();
    await Future.wait([wake.stop(), wake.stop()]);
    expect(watch.elapsedMilliseconds, lessThan(1000));

    await reset;
    await closed;
    await wake.stop();
    await wake.reset();
    wake.addPcm16(Uint8List(3200), sampleRate: 16000);
  });

  test('stop frees the native memory', () async {
    final model = File('assets/naia-wake.naia').readAsBytesSync();
    Future<void> cycles(int count) async {
      for (var i = 0; i < count; i++) {
        final wake = await NaiaWake.startWithModel(model);
        wake.addPcm16(Uint8List(320000), sampleRate: 16000);
        await wake.stop();
      }
    }

    await cycles(40);
    final before = ProcessInfo.currentRss;
    await cycles(60);
    // Leaking one model per cycle would add more than 350 MB.
    expect(ProcessInfo.currentRss - before, lessThan(100 << 20));
  });

  test(
    'a wrong sample rate shows up in detections, then audio continues',
    () async {
      final clip = clips.firstWhere((c) => c.expected == 1);
      final wake = await NaiaWake.start();
      final hits = <WakeDetection>[];
      final errors = <Object>[];
      wake.detections.listen(hits.add, onError: errors.add);
      wake.addPcm16(Uint8List(320), sampleRate: 4000);
      feed(wake, clip.pcm, clip.sampleRate, 3200);
      await wake.reset();
      await wake.stop();
      expect(errors, [isWake(NaiaWakeError.unsupportedSampleRate)]);
      expect(hits, hasLength(1));
    },
  );

  test('start rejects a corrupt model and another model version', () async {
    final model = File('assets/naia-wake.naia').readAsBytesSync();
    await expectLater(
      NaiaWake.startWithModel(Uint8List(0)),
      throwsWake(NaiaWakeError.invalidModel),
    );
    await expectLater(
      NaiaWake.startWithModel(Uint8List.sublistView(model, 0, 1000)),
      throwsWake(NaiaWakeError.invalidModel),
    );
    await expectLater(
      // The format number comes right after the "NAIA" marker.
      NaiaWake.startWithModel(Uint8List.fromList(model)..[4] = 99),
      throwsWake(NaiaWakeError.unsupportedModelVersion),
    );
  });

  test('higher sensitivity accepts the same wake phrase earlier', () async {
    final wakes = clips.where((c) => c.expected == 1).toList();
    Future<List<Duration>> times(WakeSensitivity sensitivity) async => [
      for (final hit in await detectStream(wakes, sensitivity: sensitivity))
        hit.at,
    ];

    final normal = await times(WakeSensitivity.normal);
    final high = await times(WakeSensitivity.high);
    final lowest = await times(const WakeSensitivity.threshold(0.01));
    expect(high, hasLength(normal.length));
    for (var i = 0; i < high.length; i++) {
      expect(high[i], lessThanOrEqualTo(normal[i]));
    }
    // Some scores rise so fast that they cross both thresholds at once.
    expect(high, isNot(normal));
    expect(lowest.first, lessThan(high.first));
  });

  test('a threshold outside 0 to 1 is rejected', () async {
    for (final threshold in [-0.1, 1.1, double.nan, double.infinity]) {
      await expectLater(
        NaiaWake.start(sensitivity: WakeSensitivity.threshold(threshold)),
        throwsRangeError,
      );
    }
  });

  test('cooldown blocks the next detection', () async {
    final positive = clips.where((c) => c.expected == 1).toList();
    final wake = await NaiaWake.start(cooldown: const Duration(hours: 1));
    var count = 0;
    wake.detections.listen((_) => count++);
    for (final clip in positive) {
      feed(wake, clip.pcm, clip.sampleRate, 3200);
    }
    await wake.reset();
    await wake.stop();
    expect(count, 1);
    await expectLater(
      NaiaWake.start(cooldown: const Duration(seconds: -1)),
      throwsRangeError,
    );
  });
}
