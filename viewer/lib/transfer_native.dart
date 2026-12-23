import 'dart:async';
import 'dart:ffi';
import 'dart:io';
import 'dart:ui' as ui;
import 'package:flutter/services.dart';

const _channel = MethodChannel('desktop_pilot/transfer');
const maxPngBytes = 32 * 1024 * 1024;
bool get supportsLocalTransfer => Platform.isWindows || Platform.isMacOS;

final _drop = DynamicLibrary.executable()
    .lookupFunction<
      Pointer<Uint16> Function(Int32),
      Pointer<Uint16> Function(int)
    >('pilot_file_drop');
final _bitmap = DynamicLibrary.executable()
    .lookupFunction<
      Pointer<Uint32> Function(Int32, Pointer<Uint32>, Int32, Int32),
      Pointer<Uint32> Function(int, Pointer<Uint32>, int, int)
    >('pilot_bitmap');

// Only listen for local drops while the user has the transfer panel open.
class TransferDrop {
  Timer? _timer;
  void listen(void Function(String) selected) {
    if (Platform.isWindows) {
      if (!DynamicLibrary.executable().providesSymbol('pilot_file_drop')) {
        return;
      }
      _drop(1);
      _timer = Timer.periodic(const Duration(milliseconds: 160), (_) {
        final ptr = _drop(2);
        if (ptr[0] == 0) return;
        int length = 0;
        while (length < 32768 && ptr[length] != 0) {
          length++;
        }
        final path = String.fromCharCodes(ptr.asTypedList(length));
        _drop(1);
        selected(path);
      });
    } else if (Platform.isMacOS) {
      _channel.setMethodCallHandler((call) async {
        if (call.method == 'drop' && call.arguments is String) {
          selected(call.arguments as String);
        }
      });
      _listenMac(true);
    }
  }

  Future<void> _listenMac(bool active) async {
    try {
      await _channel.invokeMethod<bool>('listen', active);
    } on MissingPluginException {
      /* Older host */
    }
  }

  void dispose() {
    if (_timer != null) {
      _timer!.cancel();
      _drop(0);
    }
    if (Platform.isMacOS) {
      _channel.setMethodCallHandler(null);
      _listenMac(false);
    }
  }
}

bool validPngHeader(Uint8List png) {
  if (png.length < 33 || png.length > maxPngBytes) return false;
  final view = ByteData.sublistView(png);
  if (view.getUint32(0) != 0x89504e47 ||
      view.getUint32(4) != 0x0d0a1a0a ||
      view.getUint32(8) != 13 ||
      view.getUint32(12) != 0x49484452) {
    return false;
  }
  final w = view.getUint32(16), h = view.getUint32(20);
  return w > 0 && h > 0 && w <= 16384 && h <= 16384 && w * h <= 16777216;
}

Future<Uint8List> readClipboardImage() async {
  Uint8List? png;
  if (Platform.isMacOS) {
    png = await _channel.invokeMethod<Uint8List>('read');
  } else if (Platform.isWindows) {
    final data = _bitmap(2, nullptr, 0, 0);
    if (data != nullptr) {
      try {
        final w = data[0], h = data[1];
        final pixels = Uint8List.fromList(
          (data + 2).cast<Uint8>().asTypedList(w * h * 4),
        );
        final decoded = Completer<ui.Image>();
        ui.decodeImageFromPixels(
          pixels,
          w,
          h,
          ui.PixelFormat.rgba8888,
          decoded.complete,
        );
        final image = await decoded.future;
        try {
          final bytes = await image.toByteData(format: ui.ImageByteFormat.png);
          if (bytes != null) png = Uint8List.sublistView(bytes);
        } finally {
          image.dispose();
        }
      } finally {
        _bitmap(0, data, 0, 0);
      }
    }
  }
  if (png == null || !validPngHeader(png)) throw StateError('clipboard');
  return png;
}

// The user explicitly chooses to replace the clipboard after the received
// file passes the normal transfer checks. Decode and re-encode locally.
Future<void> writeClipboardImage(File file, bool Function() active) async {
  final bytes = await file.open();
  late Uint8List png;
  try {
    final size = await bytes.length();
    if (size > maxPngBytes) throw StateError('size');
    png = await bytes.read(size);
  } finally {
    await bytes.close();
  }
  if (!validPngHeader(png)) throw StateError('clipboard');
  final codec = await ui.instantiateImageCodec(png);
  try {
    if (codec.frameCount != 1) throw StateError('animation');
    final image = (await codec.getNextFrame()).image;
    try {
      final raw = await image.toByteData(
        format: Platform.isMacOS
            ? ui.ImageByteFormat.png
            : ui.ImageByteFormat.rawRgba,
      );
      if (raw == null || !active()) throw StateError('clipboard');
      final pixels = Uint8List.sublistView(raw);
      if (Platform.isMacOS) {
        if (await _channel.invokeMethod<bool>('write', pixels) != true) {
          throw StateError('clipboard');
        }
      } else {
        final w = image.width, h = image.height;
        final data = _bitmap(1, nullptr, w, h);
        if (data == nullptr) throw StateError('clipboard');
        try {
          (data + 2).cast<Uint8>().asTypedList(w * h * 4).setAll(0, pixels);
          if (_bitmap(3, data, w, h) == nullptr) throw StateError('clipboard');
        } finally {
          _bitmap(0, data, 0, 0);
        }
      }
    } finally {
      image.dispose();
    }
  } finally {
    codec.dispose();
  }
}
