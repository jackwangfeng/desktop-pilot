import 'display_modes.dart';
import 'package:flutter/services.dart' show MouseCursor;
import 'dart:typed_data';
import 'dart:ui' as ui;
import 'dart:async';
import 'package:flutter/foundation.dart' show kIsWeb;

class DecodedFrame {
  /// The consumer owns the resulting image. Unchanged frames reuse its handle.
  final Future<ui.Image>? image;
  final ui.Rect? region;
  final List<int>? motionCopy;
  final int? textureId;
  final int width, height, seq, controls, bytes;
  final String title, kind;
  final bool control, desktop, instant, ime, winIme, pasteText, audio;
  final MouseCursor? pointer;
  final bool? inputOk;
  final DisplayModes? displayModes;
  final bool copyOut;
  final String? copied;
  final bool clipboard;
  final int clipboardMaxBytes;
  final String? clipText;
  DecodedFrame(
    Uint8List rgba,
    this.width,
    this.height,
    this.seq,
    this.controls,
    this.bytes,
    this.title,
    this.kind, {
    this.region,
    this.motionCopy,
    this.textureId,
    this.audio = false,
    this.displayModes,
    this.copyOut = false,
    this.copied,
    this.clipboard = false,
    this.clipboardMaxBytes = 2048,
    this.clipText,
    this.control = false,
    this.desktop = false,
    this.instant = false,
    this.ime = false,
    this.winIme = false,
    this.pasteText = false,
    this.pointer,
    this.inputOk,
  }) : image = textureId != null || kind == 'same'
           ? null
           : _snapshot(rgba, width, height, region);

  // Native bytes are a borrowed view valid only until the next decoder
  // call. ImmutableBuffer::init copies into engine-owned memory immediately,
  // before this constructor returns. Never hold the view across an await.
  static Future<ui.Image> _snapshot(
    Uint8List pixels,
    int width,
    int height,
    ui.Rect? region,
  ) {
    if (pixels.isEmpty || pixels.length != width * height * 4) {
      throw const FormatException('invalid_pixel_buffer');
    }
    if (region != null) {
      final rowBytes = region.width.toInt() * 4;
      final rows = region.height.toInt();
      final stride = width * 4;
      var src = region.top.toInt() * stride + region.left.toInt() * 4;
      final packed = Uint8List(rows * rowBytes);
      for (var pos = 0; pos < packed.length; pos += rowBytes) {
        packed.setRange(pos, pos + rowBytes, pixels, src);
        src += stride;
      }
      pixels = packed;
      width = rowBytes ~/ 4;
      height = rows;
    }
    if (kIsWeb) {
      final complete = Completer<ui.Image>();
      ui.decodeImageFromPixels(
        pixels,
        width,
        height,
        ui.PixelFormat.rgba8888,
        complete.complete,
      );
      return complete.future;
    }
    final buffer = ui.ImmutableBuffer.fromUint8List(pixels);
    return _upload(buffer, width, height);
  }

  static Future<ui.Image> _upload(
    Future<ui.ImmutableBuffer> future,
    int width,
    int height,
  ) async {
    final buffer = await future;
    ui.ImageDescriptor? descriptor;
    ui.Codec? codec;
    try {
      descriptor = ui.ImageDescriptor.raw(
        buffer,
        width: width,
        height: height,
        pixelFormat: ui.PixelFormat.rgba8888,
      );
      codec = await descriptor.instantiateCodec();
      return (await codec.getNextFrame()).image;
    } finally {
      codec?.dispose();
      descriptor?.dispose();
      buffer.dispose();
    }
  }
}
