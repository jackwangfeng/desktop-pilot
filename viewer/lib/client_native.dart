import 'display_modes.dart';
import 'dart:async';
import 'dart:convert';
import 'dart:ffi';
import 'dart:io';
import 'dart:typed_data';

import 'package:crypto/crypto.dart';

import 'client_raw.dart';
import 'frame_window.dart';
import 'motion_policy.dart';
import 'cursor_native.dart';
import 'texture_native.dart';
import 'software_surface.dart';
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

// Preserve the legacy state code for reconnect logic. Never display raw host text.
class DesktopWait extends StateError {
  DesktopWait(Object? reason)
    : hint = switch (reason) {
        'access' => '远端进程暂时无法访问当前桌面。连接已保持，正在等待恢复。',
        'display' => '远端显示器状态发生变化。连接已保持，正在重新检查。',
        'capture' => '远端画面采集失败。连接已保持，正在请求完整画面。',
        'worker' => '共享服务在线，暂时连不上桌面进程。请检查远端登录和桌面共享状态。',
        _ => '连接已保持。远端桌面暂不可用，恢复后将自动显示。',
      },
      super('desktop_wait');
  final String hint;
}

/// UI-safe messages only. The original exception may include a secret URL.
String connectionError(Object e) {
  if (e is DesktopWait) return e.hint;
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
      case 'desktop_wait':
        return '连接已保持。远端桌面暂不可用，恢复后将自动显示。';
      case 'desktop_paused':
        return '已连接共享服务，等待用户登录或桌面恢复。';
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

const _maximum = 40 * 1024 * 1024;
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

// Keep fragmented TLS records until the synchronous decoder call. A full
// frame can span hundreds of records: concatenating them into a Dart byte
// array just to copy that array into Rust would double the wire-size copy.
class _Packet {
  final _parts = <Uint8List>[];
  int length = 0;
  void add(Uint8List bytes) {
    if (bytes.isEmpty) return;
    if (_parts.length >= 65536) {
      throw const FormatException('too_many_fragments');
    }
    length += bytes.length;
    _parts.add(bytes);
  }

  void copyInto(Uint8List dest) {
    var offset = 0;
    for (final bytes in _parts) {
      dest.setRange(offset, offset + bytes.length, bytes);
      offset += bytes.length;
    }
  }

  Uint8List smallReply() {
    if (_parts.length == 1) return _parts.first;
    final bytes = Uint8List(length);
    copyInto(bytes);
    return bytes;
  }
}

class _Rust {
  String? inputLane;
  final _lib = _library();
  late final _prepare = _lib
      .lookupFunction<
        Pointer<Uint8> Function(UintPtr),
        Pointer<Uint8> Function(int)
      >('prepare');
  late final _decode = _lib.lookupFunction<Uint32 Function(), int Function()>(
    'decode',
  );
  late final _start = _lib
      .lookupFunction<
        Uint64 Function(Pointer<NativeFunction<Void Function()>>),
        int Function(Pointer<NativeFunction<Void Function()>>)
      >('decode_start');
  late final _finish = _lib
      .lookupFunction<Uint32 Function(Uint64), int Function(int)>(
        'decode_finish',
      );

  Future<int> _backgroundDecode() async {
    final done = Completer<void>();
    final notify = NativeCallable<Void Function()>.listener(
      () => done.complete(),
    );
    try {
      final job = _start(notify.nativeFunction);
      if (job == 0) throw StateError('decoder_busy');
      await done.future;
      final status = _finish(job);
      if (status == 2) throw StateError('session_changed');
      return status;
    } finally {
      notify.close();
    }
  }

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
  final _texture = DesktopTexture();
  final _damage = SoftwareDamage();
  final _partial =
      Platform.environment['PILOT_PARTIAL_UPLOAD'] != '0' &&
      (Platform.isWindows || Platform.isMacOS);
  bool get usingTexture => _texture.active;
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
    inputLane = null;
    _damage.reset();
    _texture.close();
    _reset();
  }

  late final _reset = _lib.lookupFunction<Void Function(), void Function()>(
    'reset',
  );

  Future<DecodedFrame> apply(
    _Packet input, {
    required bool secure,
    void Function(int, bool, bool, String)? onVerified,
  }) async {
    final ptr = _prepare(input.length);
    if (ptr == nullptr) throw const FormatException('invalid_input');
    input.copyInto(ptr.asTypedList(input.length));
    // Skip worker scheduling for small, usually unchanged responses.
    // Control sockets and pointer events keep running during costly frames.
    final ok = (Platform.isWindows || Platform.isMacOS) && input.length >= 1024
        ? await _backgroundDecode()
        : _decode();
    final metadata = utf8.decode(_metadata().asTypedList(_metadataLength()));
    if (ok != 1) throw FormatException(metadata);
    final m = jsonDecode(metadata) as Map<String, dynamic>;
    inputLane = secure ? m['inputLane'] as String? : null;
    final width = m['width'] as int, height = m['height'] as int;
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
    // Rust has checked both the base and digest. The next capture can
    // overlap the texture upload without guessing a sequence number.
    if (secure &&
        m['desktop'] == true &&
        m['kind'] != 'same' &&
        (m['control'] != true || inputLane != null)) {
      onVerified?.call(
        m['seq'] as int,
        m['displayModes'] != null,
        m['control'] == true && m['copyOut'] == true,
        m['kind'] as String,
      );
    }
    final textureId = secure && m['desktop'] == true
        ? _texture.present(
            _pixels(),
            width,
            height,
            m['kind'],
            m['damage'] as List?,
          )
        : null;
    final partial =
        _partial && secure && m['desktop'] == true && textureId == null;
    if (!partial) _damage.reset();
    // The constructor snapshots the borrowed pixels before returning.
    // Only the changed region needs packing on the software path.
    return DecodedFrame(
      textureId != null || m['kind'] == 'same'
          ? Uint8List(0)
          : _pixels().asTypedList(width * height * 4),
      width,
      height,
      m['seq'],
      (m['controls'] as List).length,
      input.length,
      m['window']['title'],
      m['kind'],
      region: partial
          ? _damage.update(width, height, m['kind'], m['damage'] as List?)
          : null,
      textureId: textureId,
      motionCopy: textureId == null
          ? null
          : (m['copyRect'] as List?)?.cast<int>(),
      audio: audio,
      displayModes: secure ? DisplayModes.parse(m['displayModes']) : null,
      copyOut: secure && m['copyOut'] == true,
      copied: secure && m['copyOut'] == true ? m['copied'] as String? : null,
      clipboard: secure && m['clipboard'] == true,
      clipboardMaxBytes: secure && m['clipboardMaxBytes'] == 1048576
          ? 1048576
          : 2048,
      clipText: secure ? m['clipText'] as String? : null,
      control: secure && m['control'] == true,
      desktop: m['desktop'] == true,
      instant: m['instant'] == true,
      ime: secure && m['ime'] == true,
      winIme: secure && m['winIme'] == true,
      pasteText: secure && m['pasteText'] == true,
      pointer: hasPointer ? _cursor.update(m['cursor']) : null,
      inputOk: m['inputOk'] as bool?,
    );
  }
}

class PilotTransport {
  (int, int)? stages;
  PilotTransport({this.timeout = _timeout});
  final Duration timeout;
  _Rust? _decoder;
  Socket? _socket;
  StreamIterator<Uint8List>? _chunks;
  HttpClient? _http;
  bool _closed = false;
  int? _controlSeq;
  int quality = 0;
  bool followCopies = false;
  bool _offersCopies = false;
  bool allowPrefetch = false;
  int? _prefetchedBase;
  bool _firstOfPair = false;
  FrameWindow _frames = FrameWindow();
  MotionPolicy _motion = MotionPolicy();
  bool _avcDisabled = false;
  bool get prefetched => _prefetchedBase != null;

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
      supportedProtocols: Platform.isWindows || Platform.isMacOS
          ? [
              if (Platform.environment['PILOT_PREVIEW'] != '0') ...[
                if (Platform.isWindows &&
                    Platform.environment['PILOT_H264'] == '1')
                  'pilot-avc1',
                if (Platform.environment['PILOT_PUSH'] != '0') ...[
                  if (Platform.isWindows &&
                      !_avcDisabled &&
                      Platform.environment['PILOT_H264'] != '0')
                    'pilot-avc2',
                  'pilot-hd8',
                  'pilot-hd7',
                ],
                'pilot-hd6',
                'pilot-hd5',
                'pilot-hd4',
              ],
              'pilot-hd3',
              'pilot-hd2',
              'pilot-hd1',
            ]
          : const ['pilot-hd1'],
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
      socket.setOption(SocketOption.tcpNoDelay, true);
      return socket;
    } catch (_) {
      if (mismatch) throw StateError('tls_mismatch');
      rethrow;
    } finally {
      if (identical(_pending, task)) _pending = null;
    }
  }

  Future<_Packet> _stream(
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
    final pending = _prefetchedBase;
    if (pending != null) {
      if (pending != base || events.isNotEmpty) {
        throw StateError('unexpected_prefetch');
      }
      _prefetchedBase = null;
    } else {
      _request(socket, base, events, tls, relay, tcp);
      await socket.flush();
    }
    final packet = _Packet();
    await _frames.read(chunks, _maximum, packet.add, firstOfPair: _firstOfPair);
    return packet;
  }

  void _request(
    Socket socket,
    int? base,
    List<Map<String, Object>> events,
    RegExpMatch? tls,
    RegExpMatch? relay,
    Uri? tcp, {
    bool burst = false,
  }) {
    final protocol = socket is SecureSocket && tls != null
        ? socket.selectedProtocol
        : null;
    final preview =
        base != null &&
            events.isEmpty &&
            (protocol == 'pilot-hd8' || protocol == 'pilot-avc2')
        ? _motion.choice(supportsAvc: protocol == 'pilot-avc2')
        : null;
    final body = jsonEncode({
      'preview': ?preview,
      'op': burst ? 'burst' : 'live',
      'base': base,
      if ((tls != null || relay != null) &&
          base != null &&
          _decoder?.soundModes == true)
        'sound': _decoder?._play == null ? 'mute' : 'delta',
      if (events.isNotEmpty) 'input': events,
      if (quality != 0 && base != null && _socket is SecureSocket)
        'quality': quality,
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
    final transfer =
        events.length == 1 &&
        const {'pasteText', 'clipWrite'}.contains(events.single['kind']);
    if (wire.length > (transfer ? 6 * 1048576 + 4096 : 4096)) {
      throw StateError('request_too_large');
    }
    socket.add(wire);
  }

  Future<_Packet> _reply(StreamIterator<Uint8List> chunks, int maximum) async {
    final response = _Packet();
    while (await chunks.moveNext()) {
      final chunk = chunks.current;
      final end = chunk.indexOf(10);
      if (response.length + chunk.length > maximum + 1) {
        throw const FormatException('input_too_large');
      }
      if (end < 0) {
        response.add(chunk);
      } else {
        if (end != chunk.length - 1) {
          throw const FormatException('unexpected_reply');
        }
        response.add(Uint8List.sublistView(chunk, 0, end));
        return response;
      }
    }
    throw const SocketException('session_closed');
  }

  SecureSocket? _inputSocket;
  StreamIterator<Uint8List>? _inputChunks;
  String? _lane;
  int _laneEpoch = 0;
  bool _sending = false;
  Completer<void>? _openingInput;
  bool get independentInput => _lane != null;

  void _setLane(String? next) {
    if (_lane == next) return;
    _laneEpoch++;
    _inputSocket?.destroy();
    _inputSocket = null;
    _inputChunks = null;
    _lane = next;
  }

  Future<void> sendInput(int base, List<Map<String, Object>> events) async {
    final token = _lane;
    final address = _tlsAddress.firstMatch(source);
    if (_sending ||
        token == null ||
        address == null ||
        _closed ||
        events.isEmpty ||
        events.length > 8 ||
        events.any(
          (e) =>
              const {'clipRead', 'clipWrite', 'resolution'}.contains(e['kind']),
        )) {
      throw StateError('read_only');
    }
    final epoch = _laneEpoch;
    _sending = true;
    final opening = _inputSocket == null ? Completer<void>() : null;
    _openingInput = opening;
    try {
      await _sendInput(
        address,
        epoch,
        token,
        base,
        events,
      ).timeout(const Duration(seconds: 3));
    } catch (_) {
      // Unknown delivery status. Never retry, including on the frame stream.
      if (epoch == _laneEpoch) _setLane(null);
      rethrow;
    } finally {
      _sending = false;
      _openingInput = null;
      opening?.complete();
    }
  }

  Future<void> _sendInput(
    RegExpMatch address,
    int epoch,
    String token,
    int base,
    List<Map<String, Object>> events,
  ) async {
    if (_inputSocket == null) {
      final socket = await _tls(address, _generation);
      if (_closed || epoch != _laneEpoch) {
        socket.destroy();
        throw StateError('closed');
      }
      _inputSocket = socket;
      _inputChunks = StreamIterator<Uint8List>(socket);
    }
    final request = jsonEncode({
      'op': 'input',
      'token': token,
      'base': base,
      'input': events,
    });
    final wire = utf8.encode('$request\n');
    if (wire.length > 4096) throw StateError('request_too_large');
    final socket = _inputSocket!;
    final chunks = _inputChunks!;
    socket.add(wire);
    await socket.flush();
    final ack = jsonDecode(
      utf8.decode((await _reply(chunks, 512)).smallReply()),
    );
    if (epoch == _laneEpoch && ack is Map) {
      if (ack['ok'] == true && ack['inputOk'] == false) {
        throw StateError('input_blocked');
      }
      if (ack['ok'] == false) {
        throw StateError(switch (ack['error']) {
          'expired_frame' => 'expired_frame',
          'busy' => 'input_busy',
          'read_only' || 'unauthorized' => 'read_only',
          _ => 'input_rejected',
        });
      }
    }
    if (epoch != _laneEpoch ||
        ack is! Map ||
        ack['ok'] != true ||
        ack['inputOk'] != true) {
      throw StateError('input_rejected');
    }
  }

  Future<_Packet> _post(List<int> body) async {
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
    final out = _Packet();
    await for (final part in reply) {
      if (out.length + part.length > _maximum) {
        throw const FormatException('input_too_large');
      }
      out.add(part is Uint8List ? part : Uint8List.fromList(part));
    }
    return out;
  }

  Future<DecodedFrame> read(
    int? base, {
    List<Map<String, Object>> input = const [],
  }) async {
    // Let a frame already in flight finish. Do not advance a second
    // time while the very first input is still negotiating TLS.
    final opening = _openingInput;
    if (opening != null) await opening.future;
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
    final paired = _firstOfPair;
    final watch = Stopwatch()..start();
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
        final reply = jsonDecode(utf8.decode(input.smallReply()));
        if (reply is Map && reply['ok'] == false) {
          if (reply['error'] == 'desktop_paused' &&
              reply['resume'] == true &&
              _socket is SecureSocket) {
            throw DesktopWait(reply['reason']);
          }
          throw StateError(switch (reply['error']) {
            'unauthorized' ||
            'forbidden' ||
            'invalid_token' ||
            'auth_failed' => 'unauthorized',
            'busy' => 'busy',
            'desktop_paused' => 'desktop_paused',
            'unavailable' => 'unavailable',
            'capture_failed' => 'capture_failed',
            'window_changed' || 'window_unavailable' => 'window_changed',
            _ => 'remote_error',
          });
        }
      }
      final received = watch.elapsedMicroseconds;
      stages = null;
      _firstOfPair = false;
      final rust = _decoder ??= _Rust();
      if (base == null) rust.reset();
      final generation = _generation;
      final frame = await rust.apply(
        input,
        secure: secure,
        onVerified: (seq, hasModes, canFollow, kind) {
          final decode = watch.elapsedMicroseconds - received;
          if (kind != 'same') stages = (received, decode);
          final socket = _socket;
          final tls = _tlsAddress.firstMatch(source);
          final protocol = socket is SecureSocket
              ? socket.selectedProtocol
              : null;
          if (protocol == 'pilot-avc2' || protocol == 'pilot-hd8') {
            _motion.observe(
              kind,
              input.length,
              watch.elapsedMilliseconds,
              supportsAvc: protocol == 'pilot-avc2',
            );
          }
          final canBurst = _frames.canBurst(
            input.length,
            watch.elapsedMilliseconds,
            decodeMs: decode ~/ 1000,
            duplicate: kind == 'same',
          );
          if (paired ||
              !(Platform.isWindows || Platform.isMacOS) ||
              !allowPrefetch ||
              (quality != 0 && !hasModes) ||
              (followCopies && !canFollow) ||
              _closed ||
              generation != _generation ||
              prefetched ||
              _openingInput != null ||
              base == null ||
              events.isNotEmpty ||
              input.length < 1024 ||
              socket is! SecureSocket ||
              tls == null) {
            return;
          }
          // Drain both observations before issuing a command, even if the
          // first came back unchanged or the UI disabled further prefetch.
          // Software presentation may need another full-size snapshot.
          // Never queue a second pushed reply behind that upload.
          _firstOfPair =
              rust.usingTexture &&
              (protocol == 'pilot-hd7' ||
                  protocol == 'pilot-hd8' ||
                  protocol == 'pilot-avc2') &&
              canBurst;
          _request(socket, seq, const [], tls, null, null, burst: _firstOfPair);
          _prefetchedBase = seq;
        },
      );
      if (_closed || generation != _generation) {
        (await frame.image)?.dispose();
        throw StateError('session_changed');
      }
      if (paired) _prefetchedBase = frame.seq;
      _setLane(
        frame.control &&
                frame.desktop &&
                frame.instant &&
                _tlsAddress.hasMatch(source)
            ? rust.inputLane
            : null,
      );
      _offersCopies = frame.copyOut && frame.control && frame.desktop;
      if (frame.control) _controlSeq = frame.seq;
      return frame;
    } catch (error) {
      if (error is FormatException &&
          _socket is SecureSocket &&
          (_socket as SecureSocket).selectedProtocol == 'pilot-avc2') {
        _avcDisabled = true;
      }
      if (error is StateError && error.message == 'desktop_wait') {
        // The server ended the old capture and cancelled any remaining burst.
        // Keep only the authenticated stream. Never replay actions on resume.
        _setLane(null);
        _offersCopies = false;
        _firstOfPair = false;
        _prefetchedBase = null;
        _frames = FrameWindow();
        _motion = MotionPolicy();
        _decoder?.stopAudio();
      } else {
        _disconnect();
      }
      rethrow;
    }
  }

  bool startAudio() => _decoder?.startAudio() ?? false;
  void stopAudio() => _decoder?.stopAudio();

  void _disconnect() {
    _setLane(null);
    _offersCopies = false;
    _generation++;
    _pending?.cancel();
    _pending = null;
    _socket?.destroy();
    _socket = null;
    _chunks = null;
    _frames = FrameWindow();
    _motion = MotionPolicy();
    _firstOfPair = false;
    _prefetchedBase = null;
    _http?.close(force: true);
    _http = null;
  }

  void reset() {
    if (prefetched) _disconnect();
    _setLane(null);
    _controlSeq = null;
    _decoder?.reset();
  }

  void close() {
    _closed = true;
    _disconnect();
    reset();
  }
}
