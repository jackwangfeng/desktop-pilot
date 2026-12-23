/// Only previews can change quality. The final lossless repair is independent.
/// Samples are measured through decode, before the GPU upload.
class MotionPolicy {
  final Stopwatch _age = Stopwatch()..start();
  int _slow = 0, _fast = 0, _baseline = 0, _samples = 0, _sum = 0;
  int _baselineBytes = 0, _sumBytes = 0, _misses = 0;
  bool _compact = false, _video = false;
  int _retryAt = 0, _last = -1000;

  String? choice({required bool supportsAvc}) {
    if (_age.elapsedMilliseconds - _last > 400) return null;
    if (supportsAvc && _video) return 'avc';
    return _compact ? 'compact' : null;
  }

  void observe(String kind, int bytes, int ms, {required bool supportsAvc}) {
    final now = _age.elapsedMilliseconds;
    // A poll can hit the same compositor frame between two video samples.
    // It is neither a slow decode nor a failed AVC request. Do not extend
    // the motion window, so a stopped desktop still returns to lossless.
    if (kind == 'same' && now - _last < 100) return;
    if (kind != 'mjpeg' && kind != 'h264' || now - _last > 400) {
      _slow = _fast = _baseline = _baselineBytes = 0;
      _compact = _video = false;
    }
    if (kind != 'mjpeg' && kind != 'h264') return;
    _last = now;
    if (_video) {
      // The first sample can still be JPEG during encoder setup.
      if (kind != 'h264') {
        if (++_misses >= 3) _backOff(now);
        return;
      }
      _misses = 0;
      _samples++;
      _sum += ms;
      _sumBytes += bytes;
      if (ms > 100 || (_samples == 2 && _sum > _baseline * 3)) {
        _backOff(now);
      } else if (_samples >= 6) {
        final faster = _sum * 10 <= _baseline * _samples * 9;
        final smaller = _sumBytes * 2 < _baselineBytes * _samples;
        if (!faster && !(smaller && _sum <= _baseline * _samples)) {
          _backOff(now);
        }
        _samples = _sum = _sumBytes = 0;
      }
      return;
    }
    if (kind != 'mjpeg') return;
    if (ms >= 20 && bytes >= 65536) {
      _baseline = (_baseline * _slow + ms) ~/ (_slow + 1);
      _baselineBytes = (_baselineBytes * _slow + bytes) ~/ (_slow + 1);
      _fast = 0;
      if (++_slow >= 3) {
        if (supportsAvc && now >= _retryAt) {
          _video = true;
          _samples = _sum = _sumBytes = _misses = 0;
        } else {
          _compact = true;
        }
        _slow = 0;
      }
    } else {
      _slow = 0;
      if (ms < 13) {
        if (++_fast >= 8) _compact = false;
      } else {
        _fast = 0;
      }
    }
  }

  void _backOff(int now) {
    _retryAt = now + 15000;
    _video = false;
    _compact = true;
  }
}
