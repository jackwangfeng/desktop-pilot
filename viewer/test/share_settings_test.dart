import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:pilot_viewer/share_settings.dart';
import 'package:pilot_viewer/password_login.dart';

void main() {
  testWidgets('automatic sharing is opt-in, private and read only by default', (
    tester,
  ) async {
    Map<String, Object?>? saved;
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: ShareSettings(
            port: 21118,
            fixed: true,
            active: true,
            ips: const ['192.168.0.12'],
            save: (fields) async {
              saved = fields;
              return {'port': 21118, 'fixed': true};
            },
          ),
        ),
      ),
    );
    expect(
      tester.widget<TextField>(find.byType(TextField).first).enabled,
      false,
    );
    expect(find.byType(Checkbox), findsNothing);
    await tester.ensureVisible(find.byType(Switch).last);
    await tester.tap(find.byType(Switch).last);
    await tester.pumpAndSettle();
    expect(find.byType(Checkbox), findsNWidgets(2));
    await tester.tap(find.text('保存'));
    await tester.pumpAndSettle();
    expect(saved, {
      'port': 21118,
      'startup': {'ip': '192.168.0.12', 'control': false, 'relay': false},
    });
  });
  testWidgets(
    'missing saved interface needs reselection and disabling password clears startup',
    (tester) async {
      Map<String, Object?>? saved;
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: ShareSettings(
              port: 21118,
              fixed: true,
              ips: const ['192.168.0.22'],
              startup: const {
                'ip': '192.168.0.12',
                'control': true,
                'relay': true,
              },
              save: (fields) async {
                saved = fields;
                return {'port': 21118, 'fixed': false};
              },
            ),
          ),
        ),
      );
      await tester.tap(find.text('保存'));
      await tester.pumpAndSettle();
      expect(saved, isNull);
      expect(find.textContaining('请选择可用的局域网地址'), findsOneWidget);
      await tester.tap(find.byType(Switch).first);
      await tester.pumpAndSettle();
      await tester.tap(find.text('保存'));
      await tester.pumpAndSettle();
      expect(saved, {'port': 21118, 'password': null, 'startup': null});
    },
  );
  test('IP only uses the standard LAN port', () {
    expect(loginTarget('192.168.1.12'), '192.168.1.12:21118');
    expect(loginTarget('192.168.1.12:30000'), '192.168.1.12:30000');
    expect(loginTarget('1.2.3.4'), isNull);
    expect(loginTarget('192.168.1.12:'), isNull);
  });
  testWidgets('settings validate and save a case-sensitive password', (
    tester,
  ) async {
    Map<String, Object?>? saved;
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: Builder(
            builder: (ctx) => TextButton(
              onPressed: () => showDialog<Map<String, dynamic>>(
                context: ctx,
                builder: (_) => ShareSettings(
                  port: 21118,
                  fixed: false,
                  save: (fields) async {
                    saved = fields;
                    return {'port': fields['port'], 'fixed': true};
                  },
                ),
              ),
              child: const Text('设置'),
            ),
          ),
        ),
      ),
    );
    await tester.tap(find.text('设置'));
    await tester.pumpAndSettle();
    await tester.enterText(find.byType(TextField), '65536');
    await tester.tap(find.text('保存'));
    await tester.pumpAndSettle();
    expect(saved, isNull);
    await tester.enterText(find.byType(TextField), '24488');
    await tester.tap(find.byType(Switch));
    await tester.pumpAndSettle();
    await tester.enterText(find.byType(TextField).at(1), 'Test Example42');
    await tester.tap(find.text('保存'));
    await tester.pumpAndSettle();
    expect(saved, isNull);
    await tester.enterText(find.byType(TextField).at(2), 'Test Example42');
    await tester.tap(find.text('保存'));
    await tester.pumpAndSettle();
    expect(saved, {'port': 24488, 'password': 'Test Example42'});
    expect(find.byType(ShareSettings), findsNothing);
  });
  testWidgets('temporary code starts hidden, masks again and expires', (
    tester,
  ) async {
    Widget host(bool valid) => MaterialApp(
      home: Scaffold(
        body: SizedBox(
          width: 215,
          child: HostAccess(
            address: '',
            active: true,
            fixed: true,
            relay: 0,
            issue: (_) {},
            edit: () {},
            info: {
              'address': '192.168.1.12:21118',
              'fingerprint': 'a' * 64,
              'remaining': valid ? 600 : 0,
              if (valid) 'password': 'TEST23456789',
            },
          ),
        ),
      ),
    );
    await tester.pumpWidget(host(true));
    expect(find.text('TEST 2345 6789'), findsNothing);
    await tester.tap(find.byTooltip('显示临时密码'));
    await tester.pump();
    expect(find.text('TEST 2345 6789'), findsOneWidget);
    await tester.pump(const Duration(seconds: 16));
    expect(find.text('TEST 2345 6789'), findsNothing);
    await tester.pumpWidget(host(false));
    expect(find.byTooltip('复制临时密码'), findsNothing);
    expect(find.text('已使用或过期'), findsOneWidget);
  });
}
