import 'dart:collection';

/// Store timing and byte counts only. No event bodies, frame IDs or pixels.
class SessionStats {
  static const capacity = 120;
  final _frames = Queue<({int end, int bytes, int ms})>();
  final _acks = Queue<int>();
  int _start = 0;
  int _bytes = 0;
  int get responses => _acks.length;

  void frame(int now, int bytes, int ms) {
    _frames.add((end: now, bytes: bytes, ms: ms));
    _bytes += bytes;
    if (_frames.length > capacity) {
      final expired = _frames.removeFirst();
      _start = expired.end;
      _bytes -= expired.bytes;
    }
  }

  void ack(int ms) {
    if (_acks.length == capacity) _acks.removeFirst();
    _acks.add(ms);
  }

  String _percentiles(Iterable<int> values) {
    final sorted = values.toList()..sort();
    if (sorted.isEmpty) return '暂无样本';
    int p(int percent) => sorted[(percent * sorted.length - 1) ~/ 100];
    return 'P50 ${p(50)} ms   P95 ${p(95)} ms';
  }

  String get summary {
    final elapsed = _frames.isEmpty ? 0 : _frames.last.end - _start;
    final rate = elapsed <= 0
        ? '—'
        : (_bytes * 1000 / 1024 / elapsed).toStringAsFixed(1);
    return '请求到解码完成  ${_percentiles(_frames.map((f) => f.ms))}\n'
        '输入入队到确认帧绘制  ${_percentiles(_acks)}\n'
        '最近 ${_frames.length} 帧  $rate KiB/s   输入确认 $responses 次';
  }
}
