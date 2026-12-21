import 'package:flutter/services.dart' show MouseCursor;
import 'dart:typed_data';

class DecodedFrame {
  final Uint8List rgba;
  final int width, height, seq, controls, bytes;
  final String title, kind;
  final bool control, desktop, instant, ime, audio;
  final MouseCursor? pointer;
  final bool? inputOk;
  final bool copyOut;
  final String? copied;
  final bool clipboard;
  final String? clipText;
  DecodedFrame(
    this.rgba,
    this.width,
    this.height,
    this.seq,
    this.controls,
    this.bytes,
    this.title,
    this.kind, {
    this.audio = false,
    this.copyOut = false,
    this.copied,
    this.clipboard = false,
    this.clipText,
    this.control = false,
    this.desktop = false,
    this.instant = false,
    this.ime = false,
    this.pointer,
    this.inputOk,
  });
}
