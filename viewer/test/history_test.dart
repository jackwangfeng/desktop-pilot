import 'dart:io';
import 'package:flutter_test/flutter_test.dart';
import 'package:pilot_viewer/connections.dart';

void main() {
  test('recent addresses never persist invitations', () {
    final home = Directory.systemTemp.createTempSync();
    addTearDown(() => home.deleteSync(recursive: true));
    final file = File('${home.path}/data/hosts.json');
    final recent = Connections(file);
    final link = 'pilot+tls://192.168.0.9:55321#${"a" * 64}.${"b" * 64}';
    recent.remember(link);
    recent.remember(link);
    recent.remember('pilot://127.0.0.1:4123#local');
    expect(recent.hosts, ['192.168.0.9']);
    expect(recent.invite('192.168.0.9'), link);
    expect(file.readAsStringSync(), '["192.168.0.9"]');
    final restart = Connections(file)..load();
    expect(restart.hosts, recent.hosts);
    expect(restart.invite('192.168.0.9'), isNull);
    restart.forget('192.168.0.9');
    expect(file.readAsStringSync(), '[]');
  });
}
