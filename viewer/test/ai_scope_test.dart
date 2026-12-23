import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:pilot_viewer/pilot_theme.dart';
import 'package:pilot_viewer/share_setup.dart';

void main() {
  testWidgets(
    'Desktop AI requires independent scope and write consent',
    (t) async {
      await t.binding.setSurfaceSize(const Size(700, 1000));
      addTearDown(() => t.binding.setSurfaceSize(null));
      ShareSelection? result;
      await t.pumpWidget(
        MaterialApp(
          theme: pilotTheme,
          home: Scaffold(
            body: Builder(
              builder: (context) => TextButton(
                onPressed: () async {
                  result = await showDialog<ShareSelection>(
                    context: context,
                    builder: (_) => ShareSetupDialog(
                      monitors: const [],
                      choices: const [
                        {'title': 'Editor', 'xid': 8},
                      ],
                      ips: const {'192.168.0.10'},
                      monitor: 0,
                      scope: ShareScope.window,
                      ip: '192.168.0.10',
                      xid: 8,
                      preferences: () => {},
                      editSettings: () async {},
                      stopHint: 'Ctrl+Alt+F10',
                    ),
                  );
                },
                child: const Text('Open'),
              ),
            ),
          ),
        ),
      );
      Future<void> click(String label) async {
        await t.tap(find.text(label));
        await t.pumpAndSettle();
      }

      const ai = '创建 AI 专用邀请',
          multi = '扩展到桌面可见窗口（含新窗口）',
          write = '允许 AI 填写文本和点击控件';
      await click('Open');
      expect(find.text(multi), findsNothing);
      await click(ai);
      expect(
        t
            .widget<CheckboxListTile>(
              find.widgetWithText(CheckboxListTile, multi),
            )
            .value,
        isFalse,
      );
      await click(write);
      await click(multi);
      expect(find.text('创建 AI 只读邀请'), findsOneWidget);
      await click(ai);
      await click(ai);
      expect(
        t
            .widget<CheckboxListTile>(
              find.widgetWithText(CheckboxListTile, multi),
            )
            .value,
        isFalse,
      );
      await click(multi);
      await click('创建 AI 只读邀请');
      expect(result!.scope, ShareScope.windows);
      expect(result!.ai, isTrue);
      expect(result!.write, isFalse);
      expect(result!.clipboard, isFalse);
      expect(result!.audio, isFalse);
    },
    variant: TargetPlatformVariant.only(TargetPlatform.windows),
  );
}
