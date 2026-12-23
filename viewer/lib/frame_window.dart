import 'dart:async';
import 'dart:typed_data';

/// Each HD7 burst permits two lines. Never accept a tail on the input lane
/// or the last reply. Keep the borrowed chunk instead of copying a full image.
class FrameWindow {
  Uint8List? _tail;
  int _recover = 0;
  bool _nextPushed = false;
  bool _pushed = false;
  bool _worthPairing = false;
  int _slowPulls = 0;

  int _duplicates = 0;
  bool canBurst(
    int bytes,
    int elapsedMs, {
    int decodeMs = 0,
    bool duplicate = false,
  }) {
    // A short duplicate interrupts this pair, but does not force two more
    // warm-up pulls. A busy decoder must drain before another burst.
    if (duplicate &&
        elapsedMs < 40 &&
        decodeMs < 16 &&
        bytes < 1024 &&
        ++_duplicates == 1) {
      return false;
    }
    if (!duplicate) _duplicates = 0;
    // A pushed line may already be buffered. Only the first response to
    // an actual request measures time we could overlap by sending a pair.
    if (!_pushed) {
      if (elapsedMs >= 5 && bytes >= 1024) {
        if (++_slowPulls >= 2) _worthPairing = true;
      } else {
        _slowPulls = 0;
        _worthPairing = false;
      }
    }
    // Don't get ahead of a slow consumer. Recheck after eight normal pulls.
    if (decodeMs >= 16 || elapsedMs >= 40 || bytes > 512 * 1024) {
      _recover = 8;
      _slowPulls = 0;
      _worthPairing = false;
    }
    if (_recover > 0) {
      _recover--;
      return false;
    }
    return _worthPairing && bytes >= 1024;
  }

  Future<void> read(
    StreamIterator<Uint8List> chunks,
    int maximum,
    void Function(Uint8List) add, {
    required bool firstOfPair,
  }) async {
    _pushed = _nextPushed;
    _nextPushed = firstOfPair;
    var length = 0;
    var next = _tail;
    _tail = null;
    while (true) {
      if (next == null && !await chunks.moveNext()) {
        throw const FormatException('session_closed');
      }
      final chunk = next ?? chunks.current;
      next = null;
      final end = chunk.indexOf(10);
      length += end < 0 ? chunk.length : end;
      if (length > maximum) throw const FormatException('input_too_large');
      if (end < 0) {
        add(chunk);
        continue;
      }
      if (end + 1 < chunk.length) {
        if (!firstOfPair || chunk.length - end - 1 > maximum + 1) {
          throw const FormatException('unexpected_reply');
        }
        _tail = Uint8List.sublistView(chunk, end + 1);
      }
      add(Uint8List.sublistView(chunk, 0, end));
      return;
    }
  }
}
