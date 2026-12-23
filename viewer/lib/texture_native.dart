import 'dart:ffi';
import 'dart:io';

/// A single native surface is reused across frames, including 'same' replies.
/// Device loss, software adapters and runners without the exports use ui.Image.
class DesktopTexture {
  final _host = DynamicLibrary.process();
  late final _create = _host
      .lookupFunction<Int64 Function(Int32, Int32), int Function(int, int)>(
        'pilot_texture_create',
      );
  late final _release = _host
      .lookupFunction<Void Function(Int64), void Function(int)>(
        'pilot_texture_close',
      );
  late final _update = _host
      .lookupFunction<
        Int32 Function(
          Int64,
          Pointer<Uint8>,
          Int32,
          Int32,
          Int32,
          Int32,
          Int32,
          Int32,
        ),
        int Function(int, Pointer<Uint8>, int, int, int, int, int, int)
      >('pilot_texture_update');
  int? _id;
  bool get active => _id != null;
  final _clock = Stopwatch()..start();
  int _retryAt = 0;
  int _backoff = 1000;

  // An exhausted macOS pool or a lost Windows device can recover. Stay on
  // software for a while, then initialize a new surface with a full upload.
  void _failed() {
    close();
    _retryAt = _clock.elapsedMilliseconds + _backoff;
    if (_backoff < 32000) _backoff *= 2;
  }

  int _width = 0, _height = 0;
  bool _disabled =
      !(Platform.isWindows || Platform.isMacOS) ||
      Platform.environment['PILOT_TEXTURE'] == '0';

  void close() {
    final id = _id;
    _id = null;
    if (id != null) _release(id);
  }

  int? present(
    Pointer<Uint8> pixels,
    int width,
    int height,
    String kind,
    List? damage,
  ) {
    if (_disabled || _clock.elapsedMilliseconds < _retryAt) return null;
    if (kind == 'same') return _id;
    try {
      if (_width != width || _height != height) close();
      if (_id == null) {
        final id = _create(width, height);
        if (id < 0) {
          _failed();
          return null;
        }
        _id = id;
        _width = width;
        _height = height;
        damage = null;
      }
      final rect = damage?.cast<int>() ?? [0, 0, width, height];
      if (_update(
            _id!,
            pixels,
            width,
            height,
            rect[0],
            rect[1],
            rect[2],
            rect[3],
          ) ==
          1) {
        _backoff = 1000;
        return _id;
      }
      _failed();
    } on ArgumentError {
      // Older runners don't export the texture API.
      _disabled = true;
    }
    return null;
  }
}
