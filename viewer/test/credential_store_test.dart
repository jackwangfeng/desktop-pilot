import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:pilot_viewer/access_dialog.dart';
import 'package:pilot_viewer/password_login.dart';
import 'package:pilot_viewer/pilot_theme.dart';

const host = '192.168.0.117:21128';
final pin = 'a' * 64, other = 'c' * 64, token = 'd' * 64;
String link(String value) => 'pilot+tls://$host#$value.$token';

void main() {
  late Map<String, Object?> vault;
  late CredentialStore store;
  Future<Map<String, dynamic>> request(
    String op,
    Map<String, Object?> fields,
  ) async {
    final target = fields['target'] as String;
    switch (op) {
      case 'read':
        return {'record': vault[target]};
      case 'write':
        vault[target] = fields['record'];
      case 'delete':
        vault.remove(target);
      default:
        fail('unexpected request');
    }
    return {};
  }

  setUp(() async {
    vault = {};
    await CredentialStore(
      request,
    ).save(PasswordSession(link(pin), 'test-only'));
    store = CredentialStore(request);
  });
  test(
    'restored password is scoped to host and port, without invitation token',
    () async {
      expect(vault[host], {
        'target': host,
        'pin': pin,
        'password': 'test-only',
      });
      expect(await store.read('192.168.0.117:21118'), isNull);
      vault['123456789'] = vault[host];
      await expectLater(store.read('123456789'), throwsStateError);
      await store.save(PasswordSession(link(pin), null));
      expect(await store.read(host), isNull);
    },
  );
  test('remove wins over pending write', () async {
    await Future.wait([
      store.save(PasswordSession(link(other), 'new')),
      store.remove(host),
    ]);
    expect(vault, isEmpty);
  });
  Future<void> open(
    WidgetTester tester,
    String presented,
    LoginRequest login,
  ) async {
    store = CredentialStore(request);
    await tester.pumpWidget(
      MaterialApp(
        theme: pilotTheme,
        home: Scaffold(
          body: Builder(
            builder: (ctx) => TextButton(
              onPressed: () {
                showDialog<PasswordSession>(
                  context: ctx,
                  builder: (_) => LoginDialog(
                    host,
                    store: store,
                    probe: (_) async => presented,
                    login: login,
                  ),
                );
              },
              child: const Text('Connect'),
            ),
          ),
        ),
      ),
    );
    await tester.tap(find.text('Connect'));
    await tester.pumpAndSettle();
  }

  testWidgets('restart with matching pin logs in once without retyping', (
    tester,
  ) async {
    int calls = 0;
    await open(tester, pin, (target, confirmed, password) async {
      expect((target, confirmed, password), (host, pin, 'test-only'));
      calls++;
      return link(pin);
    });
    expect(calls, 1);
    expect(find.byType(LoginDialog), findsNothing);
  });
  testWidgets('stored password requires explicit confirmation after rotation', (
    tester,
  ) async {
    int calls = 0;
    await open(tester, other, (_, confirmed, password) async {
      expect(confirmed, other);
      expect(password, 'test-only');
      calls++;
      return link(other);
    });
    expect(calls, 0);
    await tester.tap(find.text('确认新安全码并登录'));
    await tester.pumpAndSettle();
    expect(calls, 1);
  });
  testWidgets('bad saved password is discarded, not repeatedly submitted', (
    tester,
  ) async {
    int calls = 0;
    await open(tester, pin, (_, _, _) async {
      calls++;
      throw StateError('bad_password');
    });
    expect(calls, 1);
    expect(vault, isEmpty);
    expect(find.byType(TextField), findsOneWidget);
  });
  testWidgets('store unavailable leaves manual login usable', (tester) async {
    vault[host] = "unreadable";
    await open(tester, pin, (_, _, _) async => fail('unexpected login'));
    expect(find.textContaining('无法读取系统凭据'), findsOneWidget);
    expect(find.byType(TextField), findsOneWidget);
  });
}
