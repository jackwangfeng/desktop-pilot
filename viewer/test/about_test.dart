import 'dart:io';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:pilot_viewer/main.dart';
import 'package:pilot_viewer/pilot_about.dart';

void main() {
  test('Release metadata matches native bundles', () {
    expect(
      File('pubspec.yaml').readAsLinesSync(),
      contains('version: $pilotVersion+$pilotBuild'),
    );
    for (final name in [
      'macos/Runner/Configs/AppInfo.xcconfig',
      '../windows-agent/version.rc',
    ]) {
      expect(File(name).readAsStringSync(), contains(pilotCompany));
    }
  });

  testWidgets(
    'Viewer About fits a narrow screen and copies public metadata only',
    (tester) async {
      addTearDown(() => tester.binding.setSurfaceSize(null));
      await tester.binding.setSurfaceSize(const Size(320, 420));
      await tester.pumpWidget(
        const MaterialApp(home: PilotViewer(initiallyPaused: true)),
      );
      await tester.tap(find.byTooltip('关于 DesktopPilot'));
      await tester.pumpAndSettle();
      expect(find.text(pilotCompany), findsOneWidget);
      expect(find.text(pilotVersion), findsOneWidget);
      String? copied;
      tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
        SystemChannels.platform,
        (call) async {
          if (call.method == 'Clipboard.setData') {
            copied = call.arguments['text'];
          }
          return null;
        },
      );
      await tester.ensureVisible(find.text('复制版本信息'));
      await tester.tap(find.text('复制版本信息'));
      await tester.pumpAndSettle();
      expect(
        copied,
        'DesktopPilot $pilotVersion ($pilotBuild) · Android\n$pilotCompany',
      );
      expect(find.text('已复制'), findsOneWidget);
      await tester.sendKeyEvent(LogicalKeyboardKey.escape);
      await tester.pumpAndSettle();
      expect(find.text(pilotCompany), findsNothing);
      expect(find.text('已暂停'), findsOneWidget);
    },
  );
}
