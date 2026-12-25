import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:integration_test/integration_test.dart';
import 'package:naia_wake/naia_wake.dart';

import '../../test/clips.dart';

void main() {
  IntegrationTestWidgetsFlutterBinding.ensureInitialized();

  test(
    'clips from assets through the package and native library on the device',
    () async {
      final manifest = await AssetManifest.loadFromAssetBundle(rootBundle);
      final clips = [
        for (final asset in manifest.listAssets())
          if (asset.startsWith('assets/clips/'))
            Clip.parse(
              asset,
              Uint8List.sublistView(await rootBundle.load(asset)),
            ),
      ];
      expect(clips, isNotEmpty);

      final wake = await NaiaWake.start();
      var count = 0;
      wake.detections.listen((_) => count++);
      var seconds = 0.0;
      final watch = Stopwatch()..start();
      for (final clip in clips) {
        count = 0;
        wake.addPcm16(clip.pcm, sampleRate: clip.sampleRate);
        await wake.reset();
        expect(count, clip.expected, reason: clip.path);
        seconds += clip.pcm.length / 2 / clip.sampleRate;
      }
      final ms = watch.elapsedMilliseconds / seconds;
      await wake.stop();
      // ignore: avoid_print
      print(
        'NAIA: ${clips.length} clips correct, '
        '${ms.toStringAsFixed(2)} ms per second of audio',
      );
    },
  );
}
