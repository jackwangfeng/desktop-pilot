import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:pilot_viewer/access_dialog.dart';
import 'package:pilot_viewer/client_native.dart';
import 'package:pilot_viewer/connections.dart';
import 'package:pilot_viewer/main.dart';
import 'package:pilot_viewer/password_login.dart';

void main() {
  test('A paused desktop is distinct from a rejected login', () {
    expect(connectionError(StateError('desktop_paused')), contains('等待用户登录'));
  });
  test('Local login targets and ID links are disjoint and bounded', () {
    expect(loginTarget('123 456 789'), '123456789');
    expect(loginTarget('192.168.1.12:55000'), '192.168.1.12:55000');
    for (final invalid in [
      '012345678',
      '12345678',
      'user@192.168.1.1:80',
      '192.168.0.1:65536',
      '192.168.0.1:001',
      'example.org:443',
      '8.8.8.8:123',
      '123456789\n',
    ]) {
      expect(loginTarget(invalid), isNull, reason: invalid);
    }
    final link = 'pilot+relay://123456789#${"a" * 64}.${"b" * 64}';
    expect(validEndpoint(link), isTrue);
    expect(
      validEndpoint(link.replaceFirst('123456789', '123456789:80')),
      isFalse,
    );
    expect(validClipText(link), isTrue);
    final dir = Directory.systemTemp.createTempSync('pilot-history-');
    addTearDown(() => dir.deleteSync(recursive: true));
    final file = File('${dir.path}/hosts.json');
    final recent = Connections(file)..remember(link);
    expect(recent.invite('123456789'), link);
    expect(file.readAsStringSync(), '["123456789"]');
    final restored = Connections(file)..load();
    expect(restored.hosts, ['123456789']);
    expect(restored.invite('123456789'), isNull);
  });
  testWidgets(
    'Explicit password generation, masked on open, no relay until enabled',
    (tester) async {
      final ids = <int>[];
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: AccessDialog(
              id: '123456789',
              issue: (id) {
                ids.add(id);
                return {
                  'password': 'BCDF23456789',
                  'address': '192.168.0.2:6543',
                  'fingerprint': 'a' * 64,
                };
              },
              status: () => ids.isNotEmpty && ids.last != 0 ? 2 : 0,
            ),
          ),
        ),
      );
      expect(ids, isEmpty);
      await tester.tap(find.text('生成密码'));
      await tester.pumpAndSettle();
      expect(ids, [0]);
      expect(find.text('BCDF 2345 6789'), findsNothing);
      await tester.tap(find.byTooltip('显示密码'));
      await tester.pumpAndSettle();
      expect(find.text('BCDF 2345 6789'), findsOneWidget);
      await tester.tap(find.byType(Switch));
      await tester.pumpAndSettle();
      expect(find.text('BCDF 2345 6789'), findsNothing);
      await tester.tap(find.text('生成密码'));
      await tester.pumpAndSettle();
      expect(ids, [0, 123456789]);
      expect(find.text('中继已上线'), findsOneWidget);
      await tester.pumpWidget(const SizedBox());
    },
  );
}
