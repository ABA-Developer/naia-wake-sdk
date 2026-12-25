import 'dart:io';
import 'dart:typed_data';

/// Mono PCM16 from a WAV file, plus 1.6 seconds of silence like the pause
/// between utterances; without it, the cooldown blocks the next wake phrase.
class Clip {
  Clip(this.path, this.pcm, this.sampleRate);

  factory Clip.parse(String path, Uint8List bytes) {
    final data = ByteData.sublistView(bytes);
    var sampleRate = 0;
    for (var at = 12; at + 8 <= bytes.length;) {
      final id = String.fromCharCodes(bytes, at, at + 4);
      final size = data.getUint32(at + 4, Endian.little);
      if (id == 'fmt ') sampleRate = data.getUint32(at + 12, Endian.little);
      if (id == 'data') {
        final pcm = Uint8List(size + sampleRate * 16 ~/ 10 * 2)
          ..setRange(0, size, bytes, at + 8);
        return Clip(path, pcm, sampleRate);
      }
      at += 8 + size + size % 2;
    }
    throw FormatException('no audio in $path');
  }

  final String path;
  final Uint8List pcm;
  final int sampleRate;

  /// Clips in `wake` must trigger once; those in `other` must not trigger.
  int get expected => path.contains('/wake/') ? 1 : 0;
}

/// All reference clips, sorted by voice, then number.
List<Clip> readClips() {
  final clips = [
    for (final folder in ['wake', 'other'])
      for (final file in Directory('../../testdata/clips/$folder').listSync())
        Clip.parse(file.uri.path, (file as File).readAsBytesSync()),
  ];
  String key(Clip c) {
    final name = c.path.split('/').last;
    return name.substring(name.lastIndexOf('_')) + name;
  }

  return clips..sort((a, b) => key(a).compareTo(key(b)));
}
