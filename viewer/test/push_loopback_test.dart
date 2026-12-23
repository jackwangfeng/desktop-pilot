import 'package:flutter/foundation.dart' show debugPrint;
import 'dart:io';
import 'package:flutter_test/flutter_test.dart';
import 'package:pilot_viewer/client_native.dart';

void main() {
  final fixture = Platform.environment['PILOT_FIXTURE'];
  test(
    'real TLS, Rust encoder, decoder and ordered dual replies',
    () async {
      final address = await File(fixture!).readAsString();
      final uri = Uri.parse(address);
      expect(uri.host, '127.0.0.1');
      final original = endpoint;
      addTearDown(() {
        endpoint = original;
      });
      for (final delay in [0, 3, 8, 40]) {
        final gateway = await ServerSocket.bind(
          InternetAddress.loopbackIPv4,
          0,
        );
        var requests = 0;
        final bridges = <Socket>[];
        gateway.listen((client) async {
          final server = await Socket.connect(
            InternetAddress.loopbackIPv4,
            uri.port,
          );
          bridges.addAll([server, client]);
          for (final s in bridges) {
            s.setOption(SocketOption.tcpNoDelay, true);
          }
          // In the constrained case pace downstream TCP bytes at 20 Mbps.
          // Keep the uplink jitter deterministic so both peers see the same cycle.
          if (delay == 40) {
            server
                .asyncMap((data) async {
                  await Future<void>.delayed(
                    Duration(microseconds: (data.length * 8 / 20).ceil()),
                  );
                  return data;
                })
                .listen(client.add, onError: (_) {}, onDone: client.destroy);
          } else {
            server.listen(client.add, onError: (_) {}, onDone: client.destroy);
          }
          try {
            await for (final chunk in client) {
              requests++;
              if (delay > 0) {
                await Future<void>.delayed(
                  Duration(
                    milliseconds: delay == 40
                        ? delay + [-10, 0, 10][requests % 3]
                        : delay,
                  ),
                );
              }
              server.add(chunk);
            }
          } on SocketException {
            // The peer may close the TLS stream while the proxy drains.
          } finally {
            server.destroy();
          }
        });
        endpoint = address.replaceFirst(':${uri.port}#', ':${gateway.port}#');
        final transport = PilotTransport()..allowPrefetch = true;
        final timer = Stopwatch()..start();
        final durations = <int>[];
        try {
          for (int i = 0; i < 76; i++) {
            final start = timer.elapsedMicroseconds;
            final frame = await transport.read(i == 0 ? null : i);
            expect(frame.seq, i + 1);
            expect(frame.width, 1920);
            (await frame.image!).dispose();
            if (i == 10) {
              requests = 0;
            }
            if (i > 10) {
              durations.add(timer.elapsedMicroseconds - start);
            }
            if (i == 73) {
              transport.allowPrefetch = false;
            }
          }
          expect(transport.prefetched, isFalse);
          durations.sort();
          final enabled = Platform.environment['PILOT_PUSH'] != '0';
          debugPrint(
            'PUSH,${enabled ? 8 : 6},$delay,$requests,${durations.length},${durations.reduce((a, b) => a + b)},${durations[32]},${durations[61]}',
          );
          if (delay == 40) {
            expect(requests, greaterThan(58));
          } else if (enabled && delay > 0) {
            expect(requests, lessThan(52));
          }
        } finally {
          transport.close();
          await gateway.close();
          for (final s in bridges) {
            s.destroy();
          }
        }
      }
    },
    skip: fixture == null,
  );
}
