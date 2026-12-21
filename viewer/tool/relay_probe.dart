// Real native client handshake with an isolated synthetic host. Never log credentials.
import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'package:pilot_viewer/password_login.dart';

Future<void> main() async {
  var stage = 'fixture';
  try {
    final data = jsonDecode(await stdin.transform(utf8.decoder).join());
    final target = loginTarget(data['target'] as String)!;
    final code = data['password'] as String;
    final expected = data['fingerprint'] as String;
    stage = 'certificate';
    final pin = await probeFingerprint(target);
    if (pin != expected) throw StateError('mismatched_peer');
    stage = 'password';
    final link = await passwordLogin(target, pin, code);
    final token = link.split('.').last;
    if (!RegExp(r'^[0-9a-f]{64}$').hasMatch(token)) {
      throw StateError('invalid_token');
    }
    stage = 'viewer';
    final socket = await openViewerSocket(target, pin: pin);
    try {
      socket.writeln(jsonEncode({'op': 'live', 'token': token, 'base': null}));
      await socket.flush();
      final line = await socket
          .cast<List<int>>()
          .transform(utf8.decoder)
          .transform(const LineSplitter())
          .first
          .timeout(const Duration(seconds: 7));
      final frame = jsonDecode(line);
      if (frame['ok'] != true ||
          frame.containsKey('frame') ||
          frame['video']['seq'] != data['seq']) {
        throw StateError('invalid_frame');
      }
    } finally {
      socket.destroy();
    }
    stdout.writeln('TLS probe, password login and pinned live request passed');
  } catch (error) {
    if (error is StateError &&
        [
          'offline',
          'bad_password',
          'tls_mismatch',
          'invalid_reply',
        ].contains(error.message)) {
      stderr.writeln(error.message);
    }
    stderr.writeln('Failure at $stage (${error.runtimeType})');
    exitCode = 1;
  }
}
