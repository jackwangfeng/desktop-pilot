import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:math';
import 'dart:isolate';
import 'local_request.dart';

import 'package:crypto/crypto.dart';

const defaultDirectPort = 21118;
const relayHost = '180.184.132.129';
const relayPort = 80;
const _deadline = Duration(seconds: 7);
final _relayLink = RegExp(
  r'^pilot\+relay://([1-9][0-9]{8})#([a-f0-9]{64})\.([a-f0-9]{64})$',
);

RegExpMatch? relayMatch(String value) => _relayLink.firstMatch(value);
bool isDeviceId(String value) => RegExp(r'^[1-9][0-9]{8}$').hasMatch(value);
String groupCode(String code, int width) => [
  for (int i = 0; i < code.length; i += width)
    code.substring(i, min(i + width, code.length)),
].join(' ');
String safetyCode(String pin) =>
    groupCode(pin.substring(0, 16).toUpperCase(), 4);

String? loginTarget(String value) {
  final id = value.replaceAll(' ', '');
  if (isDeviceId(id)) return id;
  final parts = value.split(':');
  if (parts.length == 1) return loginTarget('$value:$defaultDirectPort');
  if (parts.length != 2) return null;
  final ip = InternetAddress.tryParse(parts.first);
  final port = int.tryParse(parts.last);
  if (ip == null ||
      ip.type != InternetAddressType.IPv4 ||
      ip.address != parts.first ||
      port == null ||
      port < 1 ||
      port > 65535 ||
      port.toString() != parts.last) {
    return null;
  }
  final b = ip.rawAddress;
  if (b[0] == 10 ||
      (b[0] == 192 && b[1] == 168) ||
      (b[0] == 172 && b[1] >= 16 && b[1] <= 31) ||
      (b[0] == 100 && b[1] >= 64 && b[1] <= 127) ||
      ip.isLoopback) {
    return value;
  }
  return null;
}

// This ID routes a connection only. It is never accepted as proof of identity.
String localDeviceId() {
  final dir =
      Platform.environment[Platform.isWindows ? 'LOCALAPPDATA' : 'HOME'];
  final file = dir == null ? null : File('$dir/.desktop-pilot/device-id');
  final fresh = (100000000 + Random.secure().nextInt(900000000)).toString();
  try {
    if (file == null) return fresh;
    if (file.existsSync()) {
      if (file.lengthSync() == 9) {
        final old = file.readAsStringSync();
        if (isDeviceId(old)) return old;
      }
      return fresh;
    }
    file.parent.createSync(recursive: true);
    file.createSync(exclusive: true);
    file.writeAsStringSync(fresh, flush: true);
  } on FileSystemException {
    /* Read-only home uses an ephemeral ID. */
  }
  return fresh;
}

Future<String> _line(Socket socket, int max, {String? join}) async {
  final reply = Completer<String>();
  final data = <int>[];
  bool http = join != null;
  void fail(Object e) {
    if (!reply.isCompleted) reply.completeError(e);
  }

  late StreamSubscription<List<int>> sub;
  sub = socket.listen(
    (chunk) {
      data.addAll(chunk);
      if (data.length > (http ? 4096 : max) || chunk.any((b) => b > 127)) {
        sub.pause();
        fail(StateError('invalid_reply'));
        return;
      }
      if (http) {
        final header = ascii.decode(data);
        if (!header.contains('\r\n\r\n')) return;
        if (!header.startsWith('HTTP/1.1 101 ') ||
            !header.endsWith('\r\n\r\n')) {
          sub.pause();
          fail(StateError('offline'));
          return;
        }
        http = false;
        data.clear();
        socket.write('DP1 JOIN $join\n');
        return;
      }
      if (data.contains(10)) {
        sub.pause();
        if (data.indexOf(10) != data.length - 1) {
          fail(StateError('invalid_reply'));
        } else {
          reply.complete(ascii.decode(data.sublist(0, data.length - 1)));
        }
      }
    },
    onError: fail,
    onDone: () => fail(StateError('unavailable')),
  );
  return reply.future.timeout(_deadline);
}

Future<SecureSocket> openViewerSocket(String target, {String? pin}) async {
  if (loginTarget(target) != target) throw StateError('invalid_endpoint');
  // A probe or login may just have released the sole relay channel.
  // Retry pairing only, before any credential or user action has been sent.
  final elapsed = Stopwatch()..start();
  for (var attempt = 0; ; attempt++) {
    try {
      return await _dial(target, pin);
    } catch (e) {
      final transient =
          (e is StateError &&
              (e.message == 'offline' || e.message == 'unavailable')) ||
          e is SocketException ||
          e is TimeoutException;
      if (!transient ||
          attempt >= 4 ||
          elapsed.elapsedMilliseconds > 4800 ||
          !isDeviceId(target)) {
        rethrow;
      }
      await Future<void>.delayed(Duration(milliseconds: 250 << attempt));
    }
  }
}

Future<SecureSocket> _dial(String target, String? pin) async {
  final relay = isDeviceId(target);
  final address = target.split(':');
  final raw = await Socket.connect(
    InternetAddress(relay ? relayHost : address.first),
    relay ? relayPort : int.parse(address.last),
    timeout: relay ? const Duration(seconds: 2) : _deadline,
  );
  var mismatch = false;
  SecureSocket? secure;
  try {
    raw.setOption(SocketOption.tcpNoDelay, true);
    if (relay) {
      raw.write(
        'GET /dp1 HTTP/1.1\r\nHost: dp-relay.zzss.fun\r\nConnection: Upgrade\r\nUpgrade: desktop-pilot\r\n\r\n',
      );
      await raw.flush();
      if (await _line(raw, 16, join: target) != 'OK') {
        throw StateError('offline');
      }
    }
    bool matches(X509Certificate? cert) =>
        cert != null &&
        (pin == null || sha256.convert(cert.der).toString() == pin);
    secure = await SecureSocket.secure(
      raw,
      context: SecurityContext(withTrustedRoots: false),
      supportedProtocols: const ['pilot-hd1'],
      onBadCertificate: (cert) {
        mismatch = !matches(cert);
        return !mismatch;
      },
    ).timeout(_deadline);
    if (!matches(secure.peerCertificate)) throw StateError('tls_mismatch');
    if (secure.selectedProtocol != 'pilot-hd1') {
      throw StateError('invalid_protocol');
    }
    return secure;
  } catch (_) {
    if (secure != null) {
      secure.destroy();
    } else {
      raw.destroy();
    }
    if (mismatch) throw StateError('tls_mismatch');
    rethrow;
  }
}

// Probe without sending credentials. A human checks this fingerprint against
// the host before the second connection, which enforces the full SHA-256 pin.
Future<String> probeFingerprint(String target) async {
  final socket = await openViewerSocket(target);
  try {
    return sha256.convert(socket.peerCertificate!.der).toString();
  } finally {
    socket.destroy();
  }
}

Future<String> passwordLogin(String target, String pin, String password) async {
  final code = password;
  if (code.isEmpty || code.runes.length > 128) {
    throw StateError('bad_password');
  }
  if (!RegExp(r'^[a-f0-9]{64}$').hasMatch(pin)) {
    throw StateError('tls_mismatch');
  }
  final socket = await openViewerSocket(target, pin: pin);
  try {
    socket.write('${jsonEncode({'op': 'login', 'password': code})}\n');
    await socket.flush();
    final reply = jsonDecode(await _line(socket, 1024));
    if (reply is! Map || reply['ok'] != true) {
      if (reply is Map && reply['error'] == 'rate_limited') {
        throw StateError('rate_limited');
      }
      throw StateError('bad_password');
    }
    final token = reply['token'];
    if (token is! String || !RegExp(r'^[a-f0-9]{64}$').hasMatch(token)) {
      throw StateError('invalid_reply');
    }
    final kind = isDeviceId(target) ? 'relay' : 'tls';
    return 'pilot+$kind://$target#$pin.$token';
  } finally {
    socket.destroy();
  }
}

/// No invitation in a stored record. Only the OS credential manager receives it.
class SavedLogin {
  SavedLogin._(this.target, this.pin, this._password);
  final String target, pin;
  final String? _password;
  bool get remembered => _password != null;
  bool matches(String candidate) => target == candidate;
  Future<PasswordSession> renew(
    String target,
    String confirmedPin,
    LoginRequest login,
  ) async {
    if (!matches(target) || !remembered) throw StateError('invalid_endpoint');
    return PasswordSession(
      await login(target, confirmedPin, _password!),
      _password,
    );
  }
}

typedef LoginRequest =
    Future<String> Function(String target, String pin, String password);

class PasswordSession extends SavedLogin {
  PasswordSession(this.link, String? password)
    : super._(
        link.split('://').last.split('#').first,
        link.split('#').last.split('.').first,
        password,
      );
  final String link;
  @override
  bool matches(String candidate) =>
      super.matches(candidate) &&
      link.startsWith(
        'pilot+${isDeviceId(candidate) ? "relay" : "tls"}://$candidate#',
      );
}

typedef CredentialRequest =
    Future<Map<String, dynamic>> Function(
      String op,
      Map<String, Object?> fields,
    );

Future<Map<String, dynamic>> _requestCredentials(
  String op,
  Map<String, Object?> fields,
) => Isolate.run(() => nativeRequest('dp_credentials', op, fields));

class CredentialStore {
  CredentialStore([this._request = _requestCredentials]);
  final CredentialRequest _request;
  static CredentialStore? forPlatform() =>
      Platform.isWindows || Platform.isMacOS ? CredentialStore() : null;

  // Serialize saves and removals so a late save cannot undo "Remove device".
  Future<void> _tail = Future.value();
  Future<Map<String, dynamic>> _call(
    String op,
    String target, [
    Map<String, String>? record,
  ]) {
    if (loginTarget(target) != target) throw StateError('invalid_endpoint');
    final result = _tail.then((_) async {
      final reply = await _request(op, {'target': target, 'record': ?record});
      if (reply.containsKey('error')) throw StateError('credential_store');
      return reply;
    });
    _tail = result.then<void>((_) {}, onError: (Object _) {});
    return result;
  }

  Future<SavedLogin?> read(String target) async {
    final record = (await _call('read', target))['record'];
    if (record == null) return null;
    if (record case {
      'target': String key,
      'pin': String pin,
      'password': String password,
    }) {
      if (key == target &&
          RegExp(r'^[a-f0-9]{64}$').hasMatch(pin) &&
          password.isNotEmpty &&
          password.runes.length <= 128) {
        return SavedLogin._(key, pin, password);
      }
    }
    throw StateError('credential_store');
  }

  Future<void> save(PasswordSession session) async {
    final target = session.target;
    if (!session.matches(target)) throw StateError('invalid_endpoint');
    if (!session.remembered) return remove(target);
    await _call('write', target, {
      'target': target,
      'pin': session.pin,
      'password': session._password!,
    });
  }

  Future<void> remove(String target) async {
    await _call('delete', target);
  }
}
