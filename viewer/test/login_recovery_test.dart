import 'dart:io';
import 'dart:convert';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:pilot_viewer/access_dialog.dart';
import 'package:pilot_viewer/password_login.dart';
import 'package:pilot_viewer/connections.dart';
import 'package:pilot_viewer/pilot_theme.dart';

const host = '192.168.0.117:21128';
const secret = 'example-only';
final first = 'a' * 64, second = 'b' * 64, third = 'c' * 64;
String link(String pin) => 'pilot+tls://$host#$pin.${"d" * 64}';

void main() {
  test(
    'password tied to exact target and invitation, never serialized',
    () async {
      final dir = Directory.systemTemp.createTempSync();
      addTearDown(() => dir.deleteSync(recursive: true));
      final file = File('${dir.path}/hosts.json');
      final history = Connections(file);
      final saved = PasswordSession(link(first), secret);
      history.remember(saved.link, session: saved);
      expect(history.session(host), same(saved));
      expect(jsonDecode(file.readAsStringSync()), [host]);
      expect((Connections(file)..load()).session(host), isNull);
      await expectLater(
        saved.renew(
          '192.168.0.117:21118',
          second,
          (_, _, _) async => fail('wrong port'),
        ),
        throwsStateError,
      );
      history.remember(link(second));
      expect(history.session(host), isNull);
      history.remember(saved.link, session: saved);
      history.forget(host);
      expect(history.session(host), isNull);
    },
  );
  testWidgets(
    'changed pin never receives cached password without confirmation, including a second change',
    (t) async {
      final calls = <String>[];
      var next = second;
      PasswordSession? result;
      await t.pumpWidget(
        MaterialApp(
          theme: pilotTheme,
          home: Scaffold(
            body: Builder(
              builder: (context) => TextButton(
                onPressed: () async {
                  result = await showDialog<PasswordSession>(
                    context: context,
                    builder: (_) => LoginDialog(
                      host,
                      previous: PasswordSession(link(first), secret),
                      probe: (_) async => next,
                      login: (target, pin, password) async {
                        expect(target, host);
                        expect(password, secret);
                        calls.add(pin);
                        if (pin == second) {
                          next = third;
                          throw StateError('tls_mismatch');
                        }
                        return link(pin);
                      },
                    ),
                  );
                },
                child: const Text('Open'),
              ),
            ),
          ),
        ),
      );
      Future<void> click(String text) async {
        await t.tap(find.text(text));
        await t.pumpAndSettle();
      }

      await click('Open');
      expect(find.text(safetyCode(second)), findsOneWidget);
      expect(find.byType(TextField), findsNothing);
      await click('取消');
      expect(calls, isEmpty);
      await click('Open');
      await click('确认新安全码并登录');
      expect(calls, [second]);
      expect(find.text(safetyCode(third)), findsOneWidget);
      await click('确认新安全码并登录');
      expect(calls, [second, third]);
      expect(result!.link, link(third));
    },
  );
  testWidgets(
    'preserve typed password on rotation but clear rejected credentials',
    (t) async {
      var probes = 0;
      final sent = <String>[];
      await t.pumpWidget(
        MaterialApp(
          theme: pilotTheme,
          home: Scaffold(
            body: LoginDialog(
              host,
              probe: (_) async => probes++ == 0 ? first : second,
              login: (_, pin, password) async {
                sent.add(password);
                throw StateError(
                  pin == first ? 'tls_mismatch' : 'bad_password',
                );
              },
            ),
          ),
        ),
      );
      await t.pumpAndSettle();
      await t.enterText(find.byType(TextField), secret);
      await t.tap(find.text('确认安全码并登录'));
      await t.pumpAndSettle();
      expect(
        t.widget<TextField>(find.byType(TextField)).controller!.text,
        secret,
      );
      expect(sent, [secret]);
      await t.tap(find.text('确认新安全码并登录'));
      await t.pumpAndSettle();
      expect(sent, [secret, secret]);
      expect(
        t.widget<TextField>(find.byType(TextField)).controller!.text,
        isEmpty,
      );
    },
  );
  test(
    'real TLS refuses old pin before writing login payload',
    () async {
      final dir = await Directory.systemTemp.createTemp();
      addTearDown(() => dir.delete(recursive: true));
      final gen = await Process.run('openssl', [
        'req',
        '-x509',
        '-newkey',
        'rsa:2048',
        '-nodes',
        '-days',
        '1',
        '-subj',
        '/CN=127.0.0.1',
        '-keyout',
        'key.pem',
        '-out',
        'cert.pem',
      ], workingDirectory: dir.path);
      expect(gen.exitCode, 0);
      final context = SecurityContext()
        ..useCertificateChain('${dir.path}/cert.pem')
        ..usePrivateKey('${dir.path}/key.pem')
        ..setAlpnProtocols(['pilot-hd1'], true);
      final server = await SecureServerSocket.bind(
        InternetAddress.loopbackIPv4,
        0,
        context,
      );
      addTearDown(server.close);
      final target = '127.0.0.1:${server.port}';
      final messages = <String>[];
      server.listen((s) {
        s
            .cast<List<int>>()
            .transform(utf8.decoder)
            .transform(const LineSplitter())
            .listen(
              (line) {
                messages.add(line);
                s.writeln(jsonEncode({'ok': true, 'token': third}));
              },
              onError: (_) {},
              onDone: s.destroy,
            );
      }, onError: (_) {});
      final pin = await probeFingerprint(target);
      await expectLater(
        passwordLogin(target, first, secret),
        throwsA(
          isA<StateError>().having((e) => e.message, 'reason', 'tls_mismatch'),
        ),
      );
      expect(messages, isEmpty);
      expect(
        await passwordLogin(target, pin, secret),
        'pilot+tls://$target#$pin.$third',
      );
      expect(jsonDecode(messages.single), {'op': 'login', 'password': secret});
    },
    skip: !Platform.isLinux,
  );
}
