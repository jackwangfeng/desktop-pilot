import 'dart:io';
import 'package:pilot_viewer/password_login.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:pilot_viewer/connections.dart';

void main() {
  test('legacy entries migrate on success and ports stay independent', () {
    final home = Directory.systemTemp.createTempSync();
    addTearDown(() => home.deleteSync(recursive: true));
    final file = File('${home.path}/hosts.json')
      ..writeAsStringSync(
        '["192.168.0.117","123456789","10.0.0.1:0","10.0.0.1:65536","10.0.0.1:123#secret"]',
      );
    final recent = Connections(file)..load();
    expect(recent.hosts, ['192.168.0.117', '123456789']);
    String invite(int port) =>
        'pilot+tls://192.168.0.117:$port#${"a" * 64}.${"b" * 64}';
    recent.remember(invite(21128));
    recent.remember(invite(21118));
    recent.remember(invite(21128));
    recent.expire(invite(21128));
    expect(recent.invite('192.168.0.117:21128'), isNull);
    expect(recent.invite('192.168.0.117:21118'), invite(21118));
    final restart = Connections(file)..load();
    expect(restart.hosts, [
      '192.168.0.117:21128',
      '192.168.0.117:21118',
      '123456789',
    ]);
    expect(loginTarget(restart.hosts.first), '192.168.0.117:21128');
    restart.forget(restart.hosts.first);
    expect(restart.hosts, ['192.168.0.117:21118', '123456789']);
  });

  test('recent addresses never persist invitations', () {
    final home = Directory.systemTemp.createTempSync();
    addTearDown(() => home.deleteSync(recursive: true));
    final file = File('${home.path}/data/hosts.json');
    final recent = Connections(file);
    final link = 'pilot+tls://192.168.0.9:55321#${"a" * 64}.${"b" * 64}';
    recent.remember(link);
    recent.remember(link);
    recent.remember('pilot://127.0.0.1:4123#local');
    expect(recent.hosts, ['192.168.0.9:55321']);
    expect(recent.invite('192.168.0.9:55321'), link);
    expect(file.readAsStringSync(), '["192.168.0.9:55321"]');
    final restart = Connections(file)..load();
    expect(restart.hosts, recent.hosts);
    expect(restart.invite('192.168.0.9:55321'), isNull);
    restart.forget('192.168.0.9:55321');
    expect(file.readAsStringSync(), '[]');
  });
}
