import 'dart:async';
import 'dart:typed_data';

// Since Flutter 3.47 the replacement is package:material_ui. This import keeps
// the example working on older versions too.
// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:naia_wake/naia_wake.dart';
import 'package:record/record.dart';

void main() => runApp(const MaterialApp(home: WakeScreen()));

class WakeScreen extends StatefulWidget {
  const WakeScreen({super.key});

  @override
  State<WakeScreen> createState() => _WakeScreenState();
}

class _WakeScreenState extends State<WakeScreen> {
  static const _sampleRate = 16000;

  final _recorder = AudioRecorder();
  late final AppLifecycleListener _lifecycle;
  StreamSubscription<Uint8List>? _audio;
  NaiaWake? _wake;

  bool _wanted = false;
  bool _visible = true;
  bool _disposed = false;
  Future<void>? _syncing;
  int _calls = 0;
  String? _error;

  bool get _listening => _audio != null;

  @override
  void initState() {
    super.initState();
    _lifecycle = AppLifecycleListener(
      onHide: () => _setVisible(false),
      // Not onShow: iOS refuses the microphone until the app is active.
      onResume: () => _setVisible(true),
    );
  }

  @override
  void dispose() {
    _disposed = true;
    _wanted = false;
    _lifecycle.dispose();
    unawaited(_sync().whenComplete(_recorder.dispose));
    super.dispose();
  }

  void _setVisible(bool visible) {
    _visible = visible;
    unawaited(_sync());
  }

  void _toggle() {
    _wanted = !_wanted;
    _error = null;
    unawaited(_sync());
  }

  /// Brings the microphone in line with what the user wants. Only one loop runs
  /// at a time, so that starting and stopping cannot overtake each other.
  Future<void> _sync() =>
      _syncing ??= _syncLoop().whenComplete(() => _syncing = null);

  Future<void> _syncLoop() async {
    while (_listening != (_wanted && _visible)) {
      try {
        await (_listening ? _stop() : _start());
      } catch (e) {
        _wanted = false;
        _error = '$e';
        await _stop();
      }
    }
    _update(() {});
  }

  void _update(VoidCallback change) {
    if (!_disposed) setState(change);
  }

  Future<void> _start() async {
    if (!await _recorder.hasPermission()) {
      throw Exception('microphone permission denied');
    }
    final wake = _wake = await NaiaWake.start();
    wake.detections.listen(
      (_) => _update(() => _calls++),
      onError: (Object e) => _update(() => _error = '$e'),
    );
    final audio = await _recorder.startStream(
      const RecordConfig(
        encoder: AudioEncoder.pcm16bits,
        sampleRate: _sampleRate,
        numChannels: 1,
      ),
    );
    _audio = audio.listen(
      (bytes) => wake.addPcm16(bytes, sampleRate: _sampleRate),
    );
  }

  Future<void> _stop() async {
    await _audio?.cancel();
    _audio = null;
    await _recorder.stop();
    await _wake?.stop();
    _wake = null;
  }

  @override
  Widget build(BuildContext context) {
    final text = Theme.of(context).textTheme;
    return Scaffold(
      appBar: AppBar(title: const Text('NAIA Wake')),
      body: Center(
        child: Column(
          mainAxisSize: MainAxisSize.min,
          spacing: 16,
          children: [
            Text(_error ?? (_listening ? 'Say "Halo NAIA"' : 'Stopped')),
            Text('$_calls', style: text.displayLarge),
            const Text('calls'),
            FilledButton(
              onPressed: _toggle,
              child: Text(_wanted ? 'Stop' : 'Start'),
            ),
          ],
        ),
      ),
    );
  }
}
