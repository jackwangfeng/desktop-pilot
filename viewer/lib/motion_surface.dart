import 'dart:async';
import 'dart:ui';

/// Show a native child only during consecutive decoded desktop updates.
/// The Flutter texture stays current beneath it for immediate fallback.
class MotionSurface {
  MotionSurface(this.present);
  final void Function(int, Rect, Offset?) present;
  Timer? _idle;
  int? _lastUpdate, _texture;
  Rect? _bounds;
  Offset? _source;
  bool get active => _bounds != null;

  void clear() {
    _idle?.cancel();
    _idle = null;
    if (active) present(-1, Rect.zero, null);
    _lastUpdate = _texture = null;
    _bounds = null;
    _source = null;
  }

  void update(int now, int texture, Rect bounds, Offset? source) {
    if (_texture != texture ||
        (_bounds != null && (_bounds != bounds || _source != source))) {
      clear();
    }
    final previous = _lastUpdate;
    _lastUpdate = now;
    _texture = texture;
    if (previous == null || now - previous > 120) return;
    if (!active) {
      present(texture, bounds, source);
      _source = source;
      _bounds = bounds;
    }
    _idle?.cancel();
    _idle = Timer(const Duration(milliseconds: 150), clear);
  }
}
