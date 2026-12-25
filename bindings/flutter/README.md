# NAIA Wake for Flutter

Detects the wake phrase "Hi/Halo NAIA" in an audio stream on Android and iOS, without internet and without installing
Rust. The model is included in the package. Requires Flutter 3.38.1 or later, and Android 7 (API 24) or iOS 13. It has
not been tested in a real iOS app or on physical phones.

## Install

```yaml
dependencies:
  naia_wake:
    git:
      url: https://github.com/ABA-Developer/naia-wake-sdk.git
      path: bindings/flutter
      ref: v1.2.0
  record: ^6.2.1 # or another microphone package that provides PCM16
```

This package does not open the microphone, so your app has to ask for permission.

`android/app/src/main/AndroidManifest.xml`:

```xml
<uses-permission android:name="android.permission.RECORD_AUDIO"/>
```

`ios/Runner/Info.plist`:

```xml
<key>NSMicrophoneUsageDescription</key>
<string>Used to listen for "Hi NAIA".</string>
```

## Quick start

```dart
import 'package:naia_wake/naia_wake.dart';
import 'package:record/record.dart';

final recorder = AudioRecorder();

Future<NaiaWake> listenForNaia(void Function() onWake) async {
  if (!await recorder.hasPermission()) {
    throw Exception('microphone permission denied');
  }

  final wake = await NaiaWake.start(); // throws NaiaWakeException on failure
  wake.detections.listen(
    (detection) => onWake(),
    onError: (Object error) => print('NAIA Wake: $error'),
  );

  final audio = await recorder.startStream(
    const RecordConfig(
      encoder: AudioEncoder.pcm16bits,
      sampleRate: 16000,
      numChannels: 1,
    ),
  );
  audio.listen((bytes) => wake.addPcm16(bytes, sampleRate: 16000));
  return wake;
}

// When you are done, and when the app goes to the background.
Future<void> stopListening(NaiaWake wake) async {
  await recorder.stop();
  await wake.stop();
}
```

[`example/lib/main.dart`](example/lib/main.dart) is a complete example that also stops when the app is hidden and starts
again when it is reopened. In a copy of this repo, `flutter create` is needed only once:

```sh
cd bindings/flutter/example
flutter create --platforms android,ios .
flutter run
```

## API

| Function | Purpose |
|---|---|
| `NaiaWake.start({sensitivity, cooldown})` | Loads the model and prepares a detector in its own isolate, so the UI stays smooth |
| `detections` | A stream of `WakeDetection` with `at` and `score`. Allows more than one listener |
| `addPcm16(bytes, sampleRate: ...)` | Sends mono little-endian PCM16. Does not wait for it to be processed |
| `reset()` | Starts over, for when the audio stream was interrupted |
| `stop()` | Stops and frees the memory. Safe to call more than once |

`sensitivity` is `WakeSensitivity.normal` (default), `WakeSensitivity.high`, or `WakeSensitivity.threshold(0.6)`.
`cooldown` is the minimum gap between detections, 1.5 seconds by default.

## Errors

A `NaiaWakeException` comes from `start()` or as an error on `detections`. Check its `error` field:

| `NaiaWakeError` | Cause |
|---|---|
| `unsupportedSampleRate` | The sample rate is outside 8,000 to 192,000 Hz. Audio sent after it is still processed |
| `invalidModel`, `unsupportedModelVersion` | The model file is corrupt or has another version. Run `flutter clean`, then rebuild |
| `internal` | An error inside the package |

Minor versions may add values, so include a default case in every `switch`.

## Capacity

- **App size** grows by about 6.3 MB on Android arm64: 5.9 MB for the model and 0.4 MB for the library.
- Every `NaiaWake` runs in its own isolate and loads its own copy of the model. One is enough for one microphone.
- The CPU load on phones has not been measured.

## Things to know

- Send audio **continuously, including during silence**. If the audio stops while `NaiaWake` keeps running, send one
  second of zeros. Otherwise the last wake phrase may be held back.
- **Background use** is not supported. Listen while the app is open, and call `stop()` when it is hidden.
- **`flutter test` on a laptop** uses a library that exists only for macOS and Linux x64. On Windows and Linux ARM,
  tests that call `NaiaWake` cannot run.

The [main README](../../README.md) explains the score, accuracy, and limits.

## Licence

Source-available under [PolyForm Noncommercial 1.0.0](../../LICENSE.md). Commercial use needs written permission from
Nusapala Berkah Autonomous, and part of the voices behind the model come from non-commercial data; see
[Licence](../../README.md#licence).
