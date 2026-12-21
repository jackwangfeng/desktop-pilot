import 'dart:convert';
import 'dart:ffi';
import 'dart:io';

import 'package:flutter/services.dart';

/// The cursor is session metadata, independent of image patches or screen zoom.
class CursorCache {
  RemoteCursor? current;
  RemoteCursor? update(Object? packet) {
    if (packet == null) return current;
    current = null;
    if (packet case [int w, int h, int x, int y, String data]) {
      if (w < 1 ||
          h < 1 ||
          w > 96 ||
          h > 96 ||
          x < 0 ||
          x >= w ||
          y < 0 ||
          y >= h ||
          data.length > 49152) {
        return null;
      }
      try {
        final bytes = base64Decode(data);
        if (bytes.length == w * h * 4) {
          current = RemoteCursor(w, h, x, y, bytes);
        }
      } on FormatException {
        return null;
      }
    }
    return current;
  }
}

class RemoteCursor extends MouseCursor {
  const RemoteCursor(this.width, this.height, this.x, this.y, this.bgra);
  final int width, height, x, y;
  final Uint8List bgra;
  @override
  String get debugDescription => 'DesktopPilot remote pointer';
  @override
  MouseCursorSession createSession(int device) => _Session(this, device);
}

class _Session extends MouseCursorSession {
  _Session(this.pointer, int device) : super(pointer, device);
  final RemoteCursor pointer;
  static const channel = MethodChannel('desktop_pilot/cursor');
  static final lib = DynamicLibrary.executable();
  static final buffer = lib
      .lookupFunction<Pointer<Uint8> Function(), Pointer<Uint8> Function()>(
        'pilot_cursor_buffer',
      );
  static final apply = lib
      .lookupFunction<
        Void Function(Int32, Int32, Int32, Int32),
        void Function(int, int, int, int)
      >('pilot_cursor_apply');
  static bool get native =>
      Platform.isWindows &&
      lib.providesSymbol('pilot_cursor_apply') &&
      lib.providesSymbol('pilot_cursor_buffer');
  @override
  Future<void> activate() async {
    final p = pointer;
    if (native) {
      buffer().asTypedList(p.bgra.length).setAll(0, p.bgra);
      apply(p.width, p.height, p.x, p.y);
    } else if (Platform.isMacOS) {
      await channel.invokeMethod<void>('apply', [
        p.width,
        p.height,
        p.x,
        p.y,
        p.bgra,
      ]);
    }
  }

  @override
  void dispose() {
    if (native) apply(0, 0, 0, 0);
    if (Platform.isMacOS) channel.invokeMethod<void>('clear');
  }
}
