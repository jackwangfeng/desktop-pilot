import 'display_modes.dart';
import 'dart:js_interop';
import 'client_raw.dart';
import 'dart:convert';
import 'package:flutter/services.dart';

@JS('pilotCursor')
external void _applyCursor(String value);

class _Pointer extends MouseCursor {
  const _Pointer(this.value);
  final String value;
  @override
  String get debugDescription => 'DesktopPilot Web cursor';
  @override
  MouseCursorSession createSession(int device) => _Session(this, device);
}

class _Session extends MouseCursorSession {
  _Session(_Pointer super.cursor, super.device);
  @override
  Future<void> activate() async => _applyCursor((cursor as _Pointer).value);
  @override
  void dispose() => _applyCursor('');
}

@JS('pilotOpen')
external JSPromise<_WebSession> _open();

extension type _WebSession(JSObject _) implements JSObject {
  external JSPromise<_Frame> read(JSNumber? base, String input, int quality);
  external bool startAudio();
  external void stopAudio();
  external void reset();
  external void close();
}

extension type _Frame(JSObject _) implements JSObject {
  external JSUint8Array get rgba;
  external int get width;
  external int get height;
  external int get seq;
  external bool get audio;
  external bool? get clipboard;
  external int? get clipboardMaxBytes;
  external String? get clipText;
  external bool get control;
  external String? get displayModes;
  external bool get desktop;
  external bool get instant;
  external bool get ime;
  external bool? get winIme;
  external bool? get inputOk;
  external String get cursor;
  external int get controls;
  external int get bytes;
  external String get title;
  external String get kind;
}

class PilotTransport {
  (int, int)? get stages => null;
  bool get independentInput => false;
  Future<void> sendInput(int base, List<Map<String, Object>> events) =>
      throw UnsupportedError('no_input_lane');
  int quality = 0;
  set followCopies(bool value) {}
  set allowPrefetch(bool value) {}
  bool get prefetched => false;
  _WebSession? _session;
  _Pointer? _pointer;
  bool _closed = false;
  Future<DecodedFrame> read(
    int? base, {
    List<Map<String, Object>> input = const [],
  }) async {
    final session = _session ??= await _open().toDart;
    if (_closed) {
      session.close();
      throw StateError('closed');
    }
    final f = await session
        .read(base?.toJS, input.isEmpty ? '' : jsonEncode(input), quality)
        .toDart;
    if (_pointer?.value != f.cursor) {
      _pointer = f.cursor.isEmpty ? null : _Pointer(f.cursor);
    }
    return DecodedFrame(
      f.rgba.toDart,
      f.width,
      f.height,
      f.seq,
      f.controls,
      f.bytes,
      f.title,
      f.kind,
      audio: f.audio,
      clipboard: f.clipboard == true,
      clipboardMaxBytes: f.clipboardMaxBytes == 1048576 ? 1048576 : 2048,
      clipText: f.clipText,
      control: f.control,
      desktop: f.desktop,
      displayModes: f.displayModes == null
          ? null
          : DisplayModes.parse(jsonDecode(f.displayModes!)),
      instant: f.instant,
      ime: f.ime,
      winIme: f.winIme == true,
      pointer: _pointer,
      inputOk: f.inputOk,
    );
  }

  bool startAudio() => _session?.startAudio() ?? false;
  void stopAudio() => _session?.stopAudio();
  void reset() => _session?.reset();
  void close() {
    _closed = true;
    _session?.close();
  }
}
