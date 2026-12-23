import 'dart:async';

/// Only a saved startup grant can be resumed. A manual stop invalidates any
/// in-flight display enumeration before it can create a replacement listener.
class ResidentShare {
  Timer? _timer;
  int _generation = 0;
  int _failures = 0;
  bool _running = false;
  bool _armed = false;
  bool get armed => _armed;
  int get generation => _generation;
  bool current(int token) => armed && token == generation;

  void arm() {
    cancel();
    _armed = true;
    _failures = 0;
  }

  void cancel() {
    _armed = false;
    _generation++;
    _timer?.cancel();
    _timer = null;
  }

  void connected() {
    _failures = 0;
    _timer?.cancel();
    _timer = null;
  }

  void retry(Future<bool> Function(int) attempt, {bool immediate = false}) {
    if (!_armed || _running || _timer != null) return;
    final token = generation;
    final seconds = 1 << _failures.clamp(0, 4);
    _timer = Timer(
      immediate ? Duration.zero : Duration(seconds: seconds),
      () async {
        _timer = null;
        if (!current(token)) return;
        _running = true;
        var success = false;
        try {
          success = await attempt(token);
        } finally {
          _running = false;
          if (current(token)) {
            if (success) {
              connected();
            } else {
              _failures++;
              retry(attempt);
            }
          }
        }
      },
    );
  }
}
