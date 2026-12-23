import 'dart:ui' as ui;

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:pilot_viewer/main.dart';

void main() {
  testWidgets('Paused viewer offers reading modes without opening a session', (
    tester,
  ) async {
    await tester.binding.setSurfaceSize(const Size(1024, 768));
    addTearDown(() => tester.binding.setSurfaceSize(null));
    await tester.pumpWidget(
      const MaterialApp(home: PilotViewer(initiallyPaused: true)),
    );
    await tester.pump();
    expect(find.text('只读'), findsOneWidget);
    expect(find.text('已暂停'), findsOneWidget);
    expect(find.byTooltip('继续接收'), findsOneWidget);

    for (final (key, label) in [
      (LogicalKeyboardKey.f2, '1:1'),
      (LogicalKeyboardKey.f3, '2×'),
      (LogicalKeyboardKey.f1, '适应'),
    ]) {
      await tester.sendKeyEvent(key);
      await tester.pump();
      final button = tester.widget<TextButton>(
        find.widgetWithText(TextButton, label),
      );
      expect(button.style!.backgroundColor!.resolve({}), accent);
    }
    await tester.binding.setSurfaceSize(const Size(340, 600));
    await tester.pumpAndSettle();
    expect(tester.takeException(), isNull);
  });

  test('Pan clamps to source boundaries in physical pixels', () {
    final recorder = ui.PictureRecorder();
    ui.Canvas(recorder);
    final picture = recorder.endRecording();
    final image = picture.toImageSync(1200, 800);
    addTearDown(image.dispose);
    addTearDown(picture.dispose);
    const view = Size(500, 300);
    const far = Offset(4000, -4000);
    expect(clampPan(image, view, 2, 1, far), const Offset(100, -100));
    expect(clampPan(image, view, 2, 2, far), const Offset(700, -500));
    expect(clampPan(image, view, 2, 0, far), Offset.zero);
  });
}
