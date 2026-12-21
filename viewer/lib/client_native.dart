import 'dart:async';
import 'dart:convert';
import 'dart:ffi';
import 'dart:io';
import 'dart:typed_data';

import 'package:crypto/crypto.dart';

import 'client_raw.dart';
import 'cursor_native.dart';
import 'password_login.dart';

String endpoint =
    Platform.environment['PILOT_SOCKET'] ??
    Platform.environment['PILOT_URL'] ??
    '';

// Validate the literal form before Uri can normalize paths or escaped fragments.
final _tlsAddress = RegExp(
  r'^pilot\+tls://((?:[0-9]{1,3}\.){3}[0-9]{1,3}):([1-9][0-9]{0,4})#([0-9a-f]{64})\.([0-9a-f]{64})$',
);
final _loopbackAddress = RegExp(
  r'^pilot://127\.0\.0\.1:([1-9][0-9]{0,4})#[a-fA-F0-9]{64}$',
);

bool validEndpoint(String address) {
  if (!Platform.isWindows && address.startsWith('/')) {
    return !address.contains('\x00');
  }
  if (relayMatch(address) != null) return true;
  final tls = _tlsAddress.firstMatch(address);
  if (tls != null) {
    final octets = tls[1]!.split('.');
    return octets.every(
          (part) =>
              (part == '0' || !part.startsWith('0')) && int.parse(part) <= 255,
        ) &&
        int.parse(octets.first) > 0 &&
        int.parse(octets.first) < 224 &&
        int.parse(tls[2]!) <= 65535;
  }
  final tcp = _loopbackAddress.firstMatch(address);
  if (tcp != null) return int.parse(tcp[1]!) <= 65535;
  if (!address.startsWith('http://127.0.0.1:')) return false;
  final url = Uri.tryParse(address);
  return url != null &&
      url.host == '127.0.0.1' &&
      url.hasPort &&
      url.port > 0 &&
      url.port <= 65535 &&
      url.userInfo.isEmpty &&
      url.fragment.isNotEmpty;
}

/// UI-safe messages only. The original exception may include a secret URL.
String connectionError(Object e) {
  if (e is StateError) {
    switch (e.message) {
      case 'bad_password':
        return '密码错误、已使用或已过期，请向共享方获取新密码。';
      case 'rate_limited':
        return '尝试次数过多，请稍后再试。';
      case 'offline':
        return '设备未上线或正在被查看，请确认对方已开启 ID 连接。';
      case 'invalid_protocol':
        return '对方未提供 DesktopPilot 远程桌面服务。';
      case 'invalid_endpoint':
        return '连接地址无效，请复制完整的共享链接。';
      case 'tls_mismatch':
        return '服务器证书指纹不匹配，已阻止连接。请向共享方核对链接。';
      case 'unauthorized':
        return '共享授权已失效或被拒绝，请获取新的链接。';
      case 'busy':
        return '共享端的查看名额已满，请稍后重试。';
      case 'unavailable':
        return '远端窗口暂时不可用，正在重试。';
      case 'capture_failed':
        return '远端窗口无法采集，请检查窗口状态和录屏权限。';
      case 'window_changed':
        return '共享窗口已变化，请让共享方重新选择窗口。';
    }
  }
  if (e is TimeoutException) return '连接超时，请检查网络和远端共享状态。';
  if (e is TlsException) return '安全连接失败，请检查共享链接及远端证书。';
  if (e is SocketException) {
    switch (e.osError?.errorCode) {
      case 61:
      case 111:
      case 10061:
        return '远端端口拒绝连接。请确认已开始共享，重启后需使用新邀请。';
      case 51:
      case 65:
      case 101:
      case 113:
      case 10051:
      case 10065:
        return '网络无法到达这台设备。请检查双方网络和共享网卡。';
      case 60:
      case 110:
      case 10060:
        return '连接超时。请检查防火墙和局域网隔离设置。';
    }
  }
  if (e is SocketException || e is HttpException) {
    return '无法连接共享端，请检查地址、网络和共享状态。';
  }
  if (e is FormatException) return '画面数据异常，正在请求完整画面。';
  return '无法读取远端画面，请检查共享状态。';
}

const _maximum = 32 * 1024 * 1024;
const _timeout = Duration(seconds: 8);

DynamicLibrary _library() {
  final override = Platform.environment['PILOT_LIB'];
  if (override != null && override.isNotEmpty) {
    return DynamicLibrary.open(override);
  }
  final executable = File(Platform.resolvedExecutable).uri;
  final path = Platform.isMacOS
      ? '../Frameworks/libpilot_web.dylib'
      : Platform.isWindows
      ? 'pilot_web.dll'
      : 'lib/libpilot_web.so';
  return DynamicLibrary.open(executable.resolve(path).toFilePath());
}

class _Rust {
  final _lib = _library();
  late final _prepare = _lib
      .lookupFunction<
        Pointer<Uint8> Function(UintPtr),
        Pointer<Uint8> Function(int)
      >('prepare');
  late final _decode = _lib.lookupFunction<Uint32 Function(), int Function()>(
    'decode',
  );
  late final _metadata = _lib
      .lookupFunction<Pointer<Uint8> Function(), Pointer<Uint8> Function()>(
        'metadata',
      );
  late final _metadataLength = _lib
      .lookupFunction<UintPtr Function(), int Function()>('metadata_len');
  late final _pixels = _lib
      .lookupFunction<Pointer<Uint8> Function(), Pointer<Uint8> Function()>(
        'pixels',
      );
  final _cursor = CursorCache();
  late final _pcm = _lib
      .lookupFunction<Pointer<Uint8> Function(), Pointer<Uint8> Function()>(
        'pcm',
      );
  late final _pcmLength = _lib
      .lookupFunction<UintPtr Function(), int Function()>('pcm_len');

  // The native player must copy the samples before returning to the decoder.
  void Function(Pointer<Uint8>, int)? _play;
  bool soundModes = false;
  bool startAudio() {
    if (!Platform.isWindows && !Platform.isMacOS) return false;
    try {
      final name = Platform.isWindows
          ? 'pilot_windows.dll'
          : '../Frameworks/libpilot_host.dylib';
      final host = DynamicLibrary.open(
        File(Platform.resolvedExecutable).uri.resolve(name).toFilePath(),
      );
      _play = host
          .lookupFunction<
            Void Function(Pointer<Uint8>, Int32),
            void Function(Pointer<Uint8>, int)
          >('pilot_audio_play');
      return true;
    } on ArgumentError {
      return false;
    }
  }

  void stopAudio() {
    _play?.call(nullptr, 0);
    _play = null;
  }

  void reset() {
    stopAudio();
    soundModes = false;
    _cursor.current = null;
    _reset();
  }

  late final _reset = _lib.lookupFunction<Void Function(), void Function()>(
    'reset',
  );

  DecodedFrame apply(Uint8List input, {required bool secure}) {
    final ptr = _prepare(input.length);
    if (ptr == nullptr) throw const FormatException('invalid_input');
    ptr.asTypedList(input.length).setAll(0, input);
    final ok = _decode();
    final metadata = utf8.decode(_metadata().asTypedList(_metadataLength()));
    if (ok != 1) throw FormatException(metadata);
    final m = jsonDecode(metadata) as Map<String, dynamic>;
    final width = m['width'] as int, height = m['height'] as int;
    // Copy before returning. The next FFI call can reallocate Rust's buffer.
    final rgba = m['kind'] == 'same'
        ? Uint8List(0)
        : Uint8List.fromList(_pixels().asTypedList(width * height * 4));
    final hasPointer =
        secure &&
        m['desktop'] == true &&
        m['control'] == true &&
        (Platform.isWindows || Platform.isMacOS);
    if (!hasPointer) _cursor.current = null;
    final audio =
        secure &&
        m['audio'] == true &&
        (Platform.isWindows || Platform.isMacOS);
    soundModes = secure && m['soundModes'] == true;
    if (!audio) {
      stopAudio();
    } else if (_play != null) {
      final n = _pcmLength();
      if (n > 0) _play!(_pcm(), n);
    }
    return DecodedFrame(
      rgba,
      width,
      height,
      m['seq'],
      (m['controls'] as List).length,
      input.length,
      m['window']['title'],
      m['kind'],
      audio: audio,
      copyOut: secure && Platform.isWindows && m['copyOut'] == true,
      copied: secure && Platform.isWindows && m['copyOut'] == true
          ? m['copied'] as String?
          : null,
      clipboard: secure && m['clipboard'] == true,
      clipText: secure ? m['clipText'] as String? : null,
      control: secure && m['control'] == true,
      desktop: m['desktop'] == true,
      instant: m['instant'] == true,
      ime: secure && m['ime'] == true,
      pointer: hasPointer ? _cursor.update(m['cursor']) : null,
      inputOk: m['inputOk'] as bool?,
    );
  }
}

class PilotTransport {
  PilotTransport({this.timeout = _timeout});
  final Duration timeout;
  _Rust? _decoder;
  Socket? _socket;
  StreamIterator<Uint8List>? _chunks;
  HttpClient? _http;
  bool _closed = false;
  int? _controlSeq;
  bool followCopies = false;
  bool _offersCopies = false;

  final String source = endpoint;

  int _generation = 0;
  ConnectionTask<SecureSocket>? _pending;

  Future<SecureSocket> _tls(RegExpMatch address, int generation) async {
    bool matches(X509Certificate? cert) =>
        cert != null && sha256.convert(cert.der).toString() == address[3];
    bool mismatch = false;
    final task = await SecureSocket.startConnect(
      InternetAddress(address[1]!),
      int.parse(address[2]!),
      supportedProtocols: const ['pilot-hd1'],
      context: SecurityContext(withTrustedRoots: false),
      onBadCertificate: (cert) {
        mismatch = !matches(cert);
        return !mismatch;
      },
    );
    if (generation != _generation) {
      task.cancel();
    } else {
      _pending = task;
    }
    try {
      final socket = await task.socket;
      // A chain accepted by the platform bypasses onBadCertificate.
      // Always check the peer on the exact socket used for this stream.
      if (!matches(socket.peerCertificate)) {
        socket.destroy();
        throw StateError('tls_mismatch');
      }
      return socket;
    } catch (_) {
      if (mismatch) throw StateError('tls_mismatch');
      rethrow;
    } finally {
      if (identical(_pending, task)) _pending = null;
    }
  }

  Future<Uint8List> _stream(
    String path,
    int? base,
    List<Map<String, Object>> events,
  ) async {
    final relay = relayMatch(path);
    final tls = _tlsAddress.firstMatch(path);
    final tcp = path.startsWith('pilot://') ? Uri.parse(path) : null;
    if (_socket == null) {
      final generation = _generation;
      final s = relay != null
          ? await openViewerSocket(relay[1]!, pin: relay[2]!)
          : tls != null
          ? await _tls(tls, generation)
          : await Socket.connect(
              tcp == null
                  ? InternetAddress(path, type: InternetAddressType.unix)
                  : InternetAddress.loopbackIPv4,
              tcp?.port ?? 0,
              timeout: timeout,
            );
      if (_closed || generation != _generation) {
        s.destroy();
        throw StateError('closed');
      }
      _socket = s;
      _chunks = StreamIterator<Uint8List>(s);
    }
    final socket = _socket!;
    final chunks = _chunks!;
    final body = jsonEncode({
      'op': 'live',
      'base': base,
      if ((tls != null || relay != null) &&
          base != null &&
          _decoder?.soundModes == true)
        'sound': _decoder?._play == null ? 'mute' : 'delta',
      if (events.isNotEmpty) 'input': events,
      if (followCopies &&
          _offersCopies &&
          base != null &&
          _socket is SecureSocket)
        'follow': true,
      if (relay != null)
        'token': relay[3]
      else if (tls != null)
        'token': tls[4]
      else if (tcp != null)
        'token': tcp.fragment,
    });
    final wire = utf8.encode('$body\n');
    if (wire.length > 4096) throw StateError('request_too_large');
    socket.add(wire);
    await socket.flush();
    final response = BytesBuilder(copy: false);
    while (await chunks.moveNext()) {
      final chunk = chunks.current;
      final end = chunk.indexOf(10);
      if (response.length + chunk.length > _maximum + 1) {
        throw const FormatException('input_too_large');
      }
      if (end < 0) {
        response.add(chunk);
      } else {
        if (end != chunk.length - 1) {
          throw const FormatException('unexpected_reply');
        }
        response.add(Uint8List.sublistView(chunk, 0, end));
        return response.takeBytes();
      }
    }
    throw const SocketException('session_closed');
  }

  Future<Uint8List> _post(List<int> body) async {
    final url = Uri.parse(source);
    if (url.scheme != 'http' ||
        url.host != '127.0.0.1' ||
        url.userInfo.isNotEmpty ||
        url.fragment.isEmpty) {
      throw StateError('set_PILOT_SOCKET_or_loopback_PILOT_URL');
    }
    final client = _http ??= HttpClient()..findProxy = (_) => 'DIRECT';
    final request = await client.postUrl(url.resolve('/frame'));
    request.followRedirects = false;
    request.headers.set('X-Pilot', url.fragment);
    request.headers.contentType = ContentType.json;
    request.add(body);
    final reply = await request.close();
    if (reply.statusCode == 401 || reply.statusCode == 403) {
      throw StateError('unauthorized');
    }
    if (reply.statusCode != 200) {
      throw HttpException('http_${reply.statusCode}');
    }
    final out = BytesBuilder(copy: false);
    await for (final part in reply) {
      if (out.length + part.length > _maximum) {
        throw const FormatException('input_too_large');
      }
      out.add(part);
    }
    return out.takeBytes();
  }

  Future<DecodedFrame> read(
    int? base, {
    List<Map<String, Object>> input = const [],
  }) async {
    final secure = _tlsAddress.hasMatch(source) || relayMatch(source) != null;
    if (input.isNotEmpty &&
        (!secure ||
            input.length > 8 ||
            _socket is! SecureSocket ||
            base == null ||
            _controlSeq != base)) {
      throw StateError("read_only");
    }
    final events = input;
    _controlSeq = null;
    if (!validEndpoint(source)) throw StateError('invalid_endpoint');
    if (_closed) throw StateError("closed");
    try {
      final input =
          await (source.startsWith('http://')
                  ? _post(utf8.encode(jsonEncode({'op': 'live', 'base': base})))
                  : _stream(source, base, events))
              .timeout(timeout);
      if (_closed) throw StateError('closed');
      // Small protocol errors have no frame. Report only known local labels.
      if (input.length <= 1024) {
        final reply = jsonDecode(utf8.decode(input));
        if (reply is Map && reply['ok'] == false) {
          throw StateError(switch (reply['error']) {
            'unauthorized' ||
            'forbidden' ||
            'invalid_token' ||
            'auth_failed' => 'unauthorized',
            'busy' => 'busy',
            'unavailable' => 'unavailable',
            'capture_failed' => 'capture_failed',
            'window_changed' || 'window_unavailable' => 'window_changed',
            _ => 'remote_error',
          });
        }
      }
      final rust = _decoder ??= _Rust();
      if (base == null) rust.reset();
      final frame = rust.apply(input, secure: secure);
      _offersCopies = frame.copyOut && frame.control && frame.desktop;
      if (frame.control) _controlSeq = frame.seq;
      return frame;
    } catch (_) {
      _disconnect();
      rethrow;
    }
  }

  bool startAudio() => _decoder?.startAudio() ?? false;
  void stopAudio() => _decoder?.stopAudio();

  void _disconnect() {
    _offersCopies = false;
    _generation++;
    _pending?.cancel();
    _pending = null;
    _socket?.destroy();
    _socket = null;
    _chunks = null;
    _http?.close(force: true);
    _http = null;
  }

  void reset() {
    _controlSeq = null;
    _decoder?.reset();
  }

  void close() {
    _closed = true;
    _disconnect();
    reset();
  }
}
