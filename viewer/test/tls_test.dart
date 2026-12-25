import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:crypto/crypto.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:pilot_viewer/client_native.dart';

void main() {
  test('only fixed desktop wait labels reach the UI', () {
    for (final entry in {
      'access': '无法访问',
      'worker': '桌面进程',
      'display': '显示器',
      'capture': '采集失败',
    }.entries) {
      expect(connectionError(DesktopWait(entry.key)), contains(entry.value));
    }
    for (final reason in [
      null,
      'secret',
      {'access': 'secret'},
    ]) {
      expect(
        connectionError(DesktopWait(reason)),
        connectionError(StateError('desktop_wait')),
      );
    }
  });
  test('socket diagnostics separate refused, unreachable and timeouts', () {
    for (final code in [61, 111, 10061]) {
      expect(
        connectionError(
          SocketException('secret', osError: OSError('secret', code)),
        ),
        contains('新邀请'),
      );
    }
    expect(
      connectionError(
        const SocketException('secret', osError: OSError('secret', 10065)),
      ),
      contains('网卡'),
    );
    expect(
      connectionError(
        const SocketException('secret', osError: OSError('secret', 10060)),
      ),
      contains('超时'),
    );
  });
  final token = 'bd' * 32;
  final pin = 'ac' * 32;
  String link(String server, String cert) => 'pilot+tls://$server#$cert.$token';
  test(
    'Only literal IPv4 endpoints with canonical port, pin, token are accepted',
    () {
      final good = link('192.168.1.22:6443', pin);
      expect(validEndpoint(good), isTrue);
      expect(validEndpoint('pilot://127.0.0.1:45321#$token'), isTrue);
      expect(validEndpoint('http://127.0.0.1:45321/#secret'), isTrue);
      for (final invalid in [
        'pilot://192.168.1.22:6443#$token',
        'http://192.168.1.22:6443/#secret',
        '$good/a',
        '$good?x',
        '$good\n',
        good.substring(0, good.length - 1),
        good.replaceFirst(pin, pin.toUpperCase()),
        good.replaceFirst(token, token.toUpperCase()),
        for (final addr in [
          'localhost:1',
          '[::1]:1',
          '127.1:3',
          '127.0.0.1:001',
          '127.0.0.1:1/path',
          '127.0.0.1:1?query',
          '127.0.0.1',
          '10.0.0.5:65536',
          '255.255.255.255:9',
          '192.168.300.1:4',
          '192.168.0.01:5',
          'user@10.1.1.1:6',
          '10.0.0.1:0',
        ])
          link(addr, pin),
      ]) {
        expect(validEndpoint(invalid), isFalse);
      }
      expect(connectionError(SocketException(good)), isNot(contains(token)));
      expect(connectionError(StateError(good)), isNot(contains(token)));
    },
  );

  test(
    'TLS pin checked before token, authorized channel sends JSONL, retries reconnect',
    () async {
      final dir = await Directory.systemTemp.createTemp('pilot-tls-test-');
      addTearDown(() => dir.delete(recursive: true));
      final generated = await Process.run('openssl', [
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
      expect(generated.exitCode, 0);
      final pem = await File('${dir.path}/cert.pem').readAsLines();
      final cert = sha256
          .convert(
            base64.decode(pem.where((line) => !line.startsWith('---')).join()),
          )
          .toString();
      final context = SecurityContext()
        ..useCertificateChain('${dir.path}/cert.pem')
        ..usePrivateKey('${dir.path}/key.pem');
      final server = await SecureServerSocket.bind(
        InternetAddress.loopbackIPv4,
        0,
        context,
      );
      addTearDown(server.close);
      final address = '127.0.0.1:${server.port}';
      final stalled = Completer<void>();
      final received = <Object>[];
      final lane = 'ef' * 32;
      bool advertise = false;
      bool pause = false;
      SecureSocket? videoSocket;
      final requested = Completer<void>();
      final sockets = <SecureSocket>[];
      addTearDown(() {
        for (final socket in sockets) {
          socket.destroy();
        }
      });
      server.listen(
        (socket) {
          sockets.add(socket);
          var silent = false;
          socket
              .cast<List<int>>()
              .transform(utf8.decoder)
              .transform(const LineSplitter())
              .listen(
                (line) {
                  received.add(jsonDecode(line));
                  if (pause) {
                    socket.writeln(
                      '{"ok":false,"error":"desktop_paused","resume":true,"reason":"capture"}',
                    );
                    return;
                  }
                  if (advertise) {
                    final req = received.last as Map;
                    if (req['op'] == 'input') {
                      expect(socket, isNot(same(videoSocket)));
                      expect(req['token'], lane);
                      socket.writeln('{"ok":true,"inputOk":true}');
                    } else if (req['base'] == null) {
                      videoSocket = socket;
                      socket.writeln(
                        jsonEncode({
                          'ok': true,
                          'desktop': true,
                          'control': true,
                          'instant': true,
                          'inputLane': lane,
                          'controls': [],
                          'window': {
                            'title': 'Test',
                            'rect': [0, 0, 1, 1],
                            'xid': 0,
                          },
                          'video': {
                            'seq': 1,
                            'base': null,
                            'kind': 'full',
                            'size': [1, 1],
                            'sha256': sha256.convert([0, 0, 0]).toString(),
                            'blocks': [
                              [
                                0,
                                0,
                                'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGNgYGAAAAAEAAH2FzhVAAAAAElFTkSuQmCC',
                              ],
                            ],
                          },
                        }),
                      );
                    } else {
                      requested.complete();
                    }
                    return;
                  }
                  if ((received.last as Map)['base'] == 99) {
                    silent = true;
                    return;
                  }
                  socket.writeln('{"ok":false,"error":"unauthorized"}');
                },
                onError: (Object _) {},
                onDone: () {
                  if (silent) stalled.complete();
                  socket.destroy();
                },
              );
        },
        onError: (Object error) {
          expect(error, isA<HandshakeException>());
        },
      );
      final original = endpoint;
      addTearDown(() {
        endpoint = original;
      });
      endpoint = link(address, pin);
      final wrong = PilotTransport();
      addTearDown(wrong.close);
      await expectLater(
        wrong.read(null),
        throwsA(predicate<Object>((e) => connectionError(e).contains('指纹'))),
      );
      expect(received, isEmpty);
      endpoint = link(address, cert);
      final client = PilotTransport();
      addTearDown(client.close);
      for (final seq in [null, 17]) {
        await expectLater(
          client.read(seq),
          throwsA(predicate<Object>((e) => connectionError(e).contains('授权'))),
        );
        expect(received.last, {'op': 'live', 'base': seq, 'token': token});
      }
      expect(received.length, 2);
      expect(sockets.length, 2);
      final retry = PilotTransport(timeout: const Duration(milliseconds: 900));
      addTearDown(retry.close);
      await expectLater(retry.read(99), throwsA(isA<TimeoutException>()));
      await stalled.future.timeout(const Duration(seconds: 3));
      await expectLater(
        retry.read(null),
        throwsA(predicate<Object>((e) => connectionError(e).contains('授权'))),
      );
      expect(sockets.length, 4);

      // Set PILOT_LIB to the native Rust decoder to exercise real frame FFI
      // and two pinned TLS sockets with a blocked second video response.
      if (Platform.environment.containsKey('PILOT_LIB')) {
        advertise = true;
        final dual = PilotTransport();
        addTearDown(dual.close);
        final first = await dual.read(null);
        (await first.image!).dispose();
        expect(dual.independentInput, isTrue);
        final pending = expectLater(dual.read(first.seq), throwsStateError);
        await requested.future.timeout(const Duration(seconds: 2));
        final events = [
          {'kind': 'move', 'x': 0, 'y': 0},
        ];
        for (int i = 0; i < 2; i++) {
          await dual.sendInput(first.seq, events);
          expect(received.last, {
            'op': 'input',
            'base': 1,
            'input': events,
            'token': lane,
          });
        }
        expect(sockets.length, 6);
        final originalSocket = videoSocket;
        videoSocket!.writeln(
          '{"ok":false,"error":"desktop_paused","resume":true}',
        );
        await pending;
        dual.reset();
        expect(dual.independentInput, isFalse);
        await expectLater(dual.sendInput(first.seq, events), throwsStateError);
        pause = true;
        await expectLater(
          dual.read(null),
          throwsA(
            isA<DesktopWait>()
                .having((e) => e.message, 'message', 'desktop_wait')
                .having(connectionError, 'hint', contains('采集失败')),
          ),
        );
        dual.reset();
        pause = false;
        final restored = await dual.read(null);
        (await restored.image!).dispose();
        expect(videoSocket, same(originalSocket));
        expect(restored.kind, 'full');
        expect(received.last, {'op': 'live', 'base': null, 'token': token});
        expect(sockets.length, 6);
        expect(dual.independentInput, isTrue);
      }
    },
    skip: Platform.isLinux
        ? false
        : 'Linux test requires OpenSSL and Dart PEM keys',
  );
}
