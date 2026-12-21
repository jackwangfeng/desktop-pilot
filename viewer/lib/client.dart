import 'package:flutter/services.dart' show MouseCursor;
import 'dart:async';
import 'dart:ui' as ui;

import 'client_native.dart' if (dart.library.js_interop) 'client_web.dart';

class PilotFrame {
  final ui.Image image;
  final int seq;
  final String title, kind;
  final int controls, bytes;
  final double ms;
  final bool control, desktop, instant, ime, audio;
  final MouseCursor? pointer;
  final bool? inputOk;
  final bool copyOut;
  final String? copied;
  final bool clipboard;
  final String? clipText;
  PilotFrame(
    this.image,
    this.seq,
    this.title,
    this.kind,
    this.controls,
    this.bytes,
    this.ms, {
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

/// One ordered receiver per viewer. The caller owns and disposes each image.
class PilotClient {
  final _transport = PilotTransport();
  set followCopies(bool value) => _transport.followCopies = value;
  int? _seq;
  ui.Image? _reference;
  bool _closed = false, _busy = false;
  int _generation = 0;

  Future<PilotFrame> next({List<Map<String, Object>> input = const []}) async {
    if (_closed || _busy) throw StateError('client_unavailable');
    _busy = true;
    final generation = _generation;
    final watch = Stopwatch()..start();
    try {
      final raw = await _transport.read(_seq, input: input);
      // An unchanged frame has already passed the decoder's sequence and digest
      // checks. Clone only the handle, avoiding another GPU upload.
      final ui.Image image;
      if (raw.kind == 'same' && _reference != null) {
        image = _reference!.clone();
      } else {
        if (raw.rgba.isEmpty) throw const FormatException('missing_reference');
        final complete = Completer<ui.Image>();
        ui.decodeImageFromPixels(
          raw.rgba,
          raw.width,
          raw.height,
          ui.PixelFormat.rgba8888,
          complete.complete,
        );
        image = await complete.future;
      }
      if (_closed || generation != _generation) {
        image.dispose();
        throw StateError('session_changed');
      }
      if (raw.kind != 'same' || _reference == null) {
        _reference?.dispose();
        _reference = image.clone();
      }
      _seq = raw.seq;
      return PilotFrame(
        image,
        raw.seq,
        raw.title,
        raw.kind,
        raw.controls,
        raw.bytes,
        watch.elapsedMicroseconds / 1000,
        audio: raw.audio,
        copyOut: raw.copyOut,
        copied: raw.copied,
        clipboard: raw.clipboard,
        clipText:
            raw.clipboard &&
                input.length == 1 &&
                input.single['kind'] == 'clipRead' &&
                raw.inputOk == true
            ? raw.clipText
            : null,
        control: raw.control,
        desktop: raw.desktop,
        instant: raw.instant,
        ime: raw.ime,
        pointer: raw.pointer,
        inputOk: raw.inputOk,
      );
    } catch (_) {
      if (!_closed) reset();
      rethrow;
    } finally {
      _busy = false;
    }
  }

  bool startAudio() => !_closed && _transport.startAudio();
  void stopAudio() => _transport.stopAudio();

  void reset() {
    if (_closed) return;
    _generation++;
    _reference?.dispose();
    _reference = null;
    _seq = null;
    _transport.reset();
  }

  void close() {
    if (_closed) return;
    _closed = true;
    _reference?.dispose();
    _reference = null;
    _transport.close();
  }
}
