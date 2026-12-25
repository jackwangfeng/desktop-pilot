import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:pilot_viewer/pilot_theme.dart';
import 'package:pilot_viewer/share_setup.dart';
import 'package:pilot_viewer/share_settings.dart';

void main() {
  testWidgets(
    'Saved copy grant follows only the matching writable primary desktop',
    (tester) async {
      await tester.binding.setSurfaceSize(const Size(820, 1100));
      addTearDown(() => tester.binding.setSurfaceSize(null));
      const address = '192.168.0.117';
      Future<void> show(
        String ip,
        bool control, {
        bool isolated = false,
      }) async {
        await tester.pumpWidget(
          MaterialApp(
            home: Scaffold(
              body: ShareSetupDialog(
                key: UniqueKey(),
                invitationOnly: isolated,
                startWithRelay: isolated,
                monitors: const ['Main', 'Secondary'],
                choices: const [],
                ips: const {address},
                monitor: 0,
                scope: ShareScope.desktop,
                ip: address,
                xid: 0,
                preferences: () => {
                  'fixed': isolated,
                  'startup': {'ip': ip, 'control': control, 'copyOut': true},
                },
                editSettings: () async {},
                stopHint: 'Stop',
              ),
            ),
          ),
        );
        await tester.pumpAndSettle();
        expect(find.text('自动发送新复制的文本到控制端'), findsNothing);
        await tester.tap(find.text('允许远程控制整个桌面'));
        await tester.pumpAndSettle();
      }

      bool selected() => tester
          .widget<CheckboxListTile>(
            find.widgetWithText(CheckboxListTile, '自动发送新复制的文本到控制端'),
          )
          .value!;
      await show(address, true, isolated: true);
      expect(selected(), isFalse);
      expect(find.textContaining('单独分配邀请端口'), findsOneWidget);
      expect(find.text('开启 ID 共享并允许控制'), findsOneWidget);
      final fixed = find.widgetWithText(CheckboxListTile, '允许普通共享永久密码登录');
      expect(tester.widget<CheckboxListTile>(fixed).value, true);
      await tester.tap(fixed);
      await tester.pumpAndSettle();
      expect(tester.widget<CheckboxListTile>(fixed).value, false);

      await tester.tap(find.text('允许 ID 中继'));
      await tester.pumpAndSettle();
      expect(find.text('局域网共享并允许控制'), findsOneWidget);
      expect(find.textContaining('· 修改'), findsNothing);
      await show(address, true);
      expect(selected(), isTrue);
      await tester.tap(find.text('自动发送新复制的文本到控制端'));
      await tester.pumpAndSettle();
      expect(selected(), isFalse);
      await show('192.168.0.118', true);
      expect(selected(), isFalse);
      await show(address, false);
      expect(selected(), isFalse);
      await show(address, true);
      await tester.tap(find.text('Main'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Secondary').last);
      await tester.pumpAndSettle();
      await tester.tap(find.text('允许远程控制整个桌面'));
      await tester.pumpAndSettle();
      expect(selected(), isFalse);
    },
    variant: TargetPlatformVariant.only(TargetPlatform.windows),
  );

  testWidgets(
    'Windows share resets permissions when switching target and keeps actions visible',
    (tester) async {
      addTearDown(() => tester.binding.setSurfaceSize(null));
      await tester.binding.setSurfaceSize(const Size(740, 820));
      ShareSelection? submitted;
      await tester.pumpWidget(
        MaterialApp(
          theme: pilotTheme,
          home: Scaffold(
            body: Builder(
              builder: (context) => TextButton(
                onPressed: () async {
                  submitted = await showDialog<ShareSelection>(
                    context: context,
                    builder: (_) => ShareSetupDialog(
                      monitors: const ['Main'],
                      choices: const [
                        {'title': 'Editor', 'xid': 12},
                      ],
                      ips: const {'192.168.0.12'},
                      monitor: 0,
                      scope: ShareScope.desktop,
                      ip: '192.168.0.12',
                      xid: 12,
                      preferences: () => {'autoPort': true},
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
        final target = find.text(label);
        await tester.ensureVisible(target);
        await tester.pumpAndSettle();
        await tester.tap(target);
        await tester.pumpAndSettle();
      }

      await click('Open');
      expect(
        Theme.of(tester.element(find.text('共享本机'))).colorScheme.primary,
        PilotColors.blue,
      );
      await click('共享系统声音');
      await click('允许远程控制整个桌面');
      await click('自动发送新复制的文本到控制端');
      await click('允许读写文本剪贴板');
      await click('窗口');
      await click('仅本机 / 手动转发');
      await click('局域网直连 · 192.168.0.12');
      await click('允许密码登录的 AI 操作此窗口');
      expect(find.text('局域网共享并允许控制'), findsOneWidget);
      await click('创建 AI 专用邀请');
      expect(find.text('创建 AI 只读邀请'), findsOneWidget);
      await click('创建 AI 专用邀请');
      expect(find.text('局域网只读共享'), findsOneWidget);
      await click('桌面');
      expect(find.text('允许读写文本剪贴板'), findsNothing);
      await tester.binding.setSurfaceSize(const Size(320, 420));
      await tester.pumpAndSettle();
      expect(find.text('局域网只读共享').hitTestable(), findsOneWidget);
      await click('局域网只读共享');
      expect(submitted, (
        scope: ShareScope.desktop,
        ip: '192.168.0.12',
        monitor: 0,
        xid: 12,
        write: false,
        clipboard: false,
        copyOut: false,
        relay: false,
        fixed: false,
        audio: false,
        ai: false,
      ));
    },
    variant: TargetPlatformVariant.only(TargetPlatform.windows),
  );

  testWidgets(
    'macOS extended password settings keep errors and actions visible at small sizes',
    (tester) async {
      addTearDown(() => tester.binding.setSurfaceSize(null));
      await tester.binding.setSurfaceSize(const Size(340, 450));
      await tester.pumpWidget(
        MaterialApp(
          theme: pilotTheme,
          home: const Scaffold(
            body: ShareSettings(
              port: 21118,
              autoPort: false,
              fixed: true,
              ips: ['192.168.0.12'],
              startup: {'ip': '192.168.0.12', 'control': true},
            ),
          ),
        ),
      );
      expect(find.text('允许远程操作 Mac 锁屏'), findsOneWidget);
      await tester.enterText(find.byType(TextField).first, '0');
      await tester.ensureVisible(find.text('自动开启 ID 中继'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('保存'));
      await tester.pumpAndSettle();
      expect(find.textContaining('65535').hitTestable(), findsOneWidget);
      expect(find.text('取消').hitTestable(), findsOneWidget);
    },
    variant: TargetPlatformVariant.only(TargetPlatform.macOS),
  );
}
