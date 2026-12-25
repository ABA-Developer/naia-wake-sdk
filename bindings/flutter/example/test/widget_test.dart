import 'dart:async';

// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:naia_wake_example/main.dart';

/// A fake recorder: logs calls and holds back the microphone permission answer.
void main() {
  late List<String> calls;
  late Completer<bool> permission;

  setUp(() {
    calls = [];
    permission = Completer();
    TestWidgetsFlutterBinding.ensureInitialized();
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(
          const MethodChannel('com.llfbandit.record/messages'),
          (call) {
            calls.add(call.method);
            return call.method == 'hasPermission' ? permission.future : null;
          },
        );
  });

  // Time in widget tests is fake, so the chain of calls to the recorder only
  // finishes after switching to real time and back a few times.
  Future<void> settle(WidgetTester tester) async {
    for (var i = 0; i < 10; i++) {
      await tester.runAsync(
        () => Future<void>.delayed(const Duration(milliseconds: 5)),
      );
      await tester.pump();
    }
  }

  testWidgets('screen closed while idle', (tester) async {
    await tester.pumpWidget(const MaterialApp(home: WakeScreen()));
    await tester.pumpWidget(const SizedBox());
    await settle(tester);
    expect(tester.takeException(), isNull);
    expect(calls.last, 'dispose');
  });

  testWidgets('screen closed while asking for microphone permission', (
    tester,
  ) async {
    await tester.pumpWidget(const MaterialApp(home: WakeScreen()));
    await tester.tap(find.text('Start'));
    await settle(tester);
    expect(calls, contains('hasPermission'));

    await tester.pumpWidget(const SizedBox());
    await settle(tester);
    expect(calls, isNot(contains('dispose')), reason: 'recorder still in use');

    permission.complete(false);
    await settle(tester);
    expect(tester.takeException(), isNull);
    expect(calls.last, 'dispose');
  });
}
