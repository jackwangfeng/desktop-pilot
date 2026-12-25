import 'display_modes.dart';
import 'software_surface.dart';
import 'package:flutter/foundation.dart' show listEquals;
import 'package:flutter/services.dart' show MouseCursor;
import 'dart:async';
import 'dart:ui' as ui;

import 'client_native.dart' if (dart.library.js_interop) 'client_web.dart';

class PilotFrame {
  final ui.Image? image;
  final SoftwarePatch? patch;
  void dispose() {
    image?.dispose();
    patch?.image.dispose();
  }

  final List<int>? motionCopy;
  final int? textureId, textureWidth, textureHeight;
  int get width => image?.width ?? textureWidth!;
  int get height => image?.height ?? textureHeight!;
  final int seq;
  final String title, kind;
  final int controls, bytes;
  final double ms;
  final bool control, desktop, instant, ime, winIme, pasteText, audio;
  final MouseCursor? pointer;
  final bool? inputOk;
  final DisplayModes? displayModes;
  final bool copyOut;
  final String? copied;
  final bool clipboard;
  final int clipboardMaxBytes;
  final String? clipText;
  bool sameSurface(PilotFrame other) =>
      textureId != null &&
      textureId == other.textureId &&
      desktop &&
      other.desktop &&
      width == other.width &&
      height == other.height &&
      control == other.control &&
      instant == other.instant &&
      ime == other.ime &&
      winIme == other.winIme &&
      pasteText == other.pasteText &&
      pointer == other.pointer &&
      clipboard == other.clipboard &&
      clipboardMaxBytes == other.clipboardMaxBytes &&
      copyOut == other.copyOut &&
      audio == other.audio &&
      displayModes?.output == other.displayModes?.output &&
      displayModes?.current == other.displayModes?.current &&
      displayModes?.pixels == other.displayModes?.pixels &&
      displayModes?.original == other.displayModes?.original &&
      listEquals(displayModes?.modes, other.displayModes?.modes);

  PilotFrame(
    this.image,
    this.seq,
    this.title,
    this.kind,
    this.controls,
    this.bytes,
    this.ms, {
    this.patch,
    this.motionCopy,
    this.textureId,
    this.textureWidth,
    this.textureHeight,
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
  });
}

/// One ordered receiver per viewer. The caller owns and disposes each image.
class PilotClient {
  final _transport = PilotTransport();
  (int, int)? get stages => _transport.stages;
  set allowPrefetch(bool value) => _transport.allowPrefetch = value;
  bool get prefetched => _transport.prefetched;
  set quality(int value) => _transport.quality = value;
  set followCopies(bool value) => _transport.followCopies = value;
  int? _seq;
  ui.Image? _reference;
  SoftwarePatch? _patch;
  void _clearImages() {
    _reference?.dispose();
    _reference = null;
    _patch?.image.dispose();
    _patch = null;
  }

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
      final decoded = raw.image == null ? null : await raw.image!;
      if (_closed || generation != _generation) {
        decoded?.dispose();
        throw StateError('session_changed');
      }
      if (raw.textureId != null) {
        _clearImages();
      } else if (raw.kind == 'same' || raw.region != null) {
        if (_reference?.width != raw.width ||
            _reference?.height != raw.height) {
          decoded?.dispose();
          throw const FormatException('missing_reference');
        }
        if (raw.region != null) {
          _patch?.image.dispose();
          _patch = SoftwarePatch(decoded!, raw.region!);
        }
      } else {
        _clearImages();
        _reference = decoded!;
      }
      _seq = raw.seq;
      return PilotFrame(
        _reference?.clone(),
        raw.seq,
        raw.title,
        raw.kind,
        raw.controls,
        raw.bytes,
        watch.elapsedMicroseconds / 1000,
        patch: _patch?.clone(),
        textureId: raw.textureId,
        motionCopy: raw.motionCopy,
        textureWidth: raw.width,
        textureHeight: raw.height,
        audio: raw.audio,
        displayModes: raw.displayModes,
        copyOut: raw.copyOut,
        copied: raw.copied,
        clipboard: raw.clipboard,
        clipboardMaxBytes: raw.clipboardMaxBytes,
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
        winIme: raw.winIme,
        pasteText: raw.pasteText,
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

  bool get independentInput =>
      !_closed && _seq != null && _transport.independentInput;
  Future<void> sendInput(int base, List<Map<String, Object>> events) {
    if (!independentInput || base != _seq) throw StateError('expired_frame');
    return _transport.sendInput(base, events);
  }

  bool startAudio() => !_closed && _transport.startAudio();
  void stopAudio() => _transport.stopAudio();

  void reset() {
    if (_closed) return;
    _generation++;
    _clearImages();
    _seq = null;
    _transport.reset();
  }

  void close() {
    if (_closed) return;
    _closed = true;
    _clearImages();
    _transport.close();
  }
}
