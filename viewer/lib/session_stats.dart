import 'dart:collection';

/// Store timing and byte counts only. No event bodies, frame IDs or pixels.
class SessionStats {
  static const capacity = 120;
  final _frames = Queue<({int end, int bytes, int ms})>();
  final _acks = Queue<int>();
  final _direct = Queue<int>();
  int _start = 0;
  int _bytes = 0;
  int get responses => _acks.length + _direct.length;

  // Only the most recent drag. Count changed images submitted by Flutter,
  // not polling replies. A stationary hold is part of the measured gesture.
  final _gaps = Queue<int>();
  int? _lastDragFrame;
  int _dragStart = 0, _dragEnd = 0, _updates = 0, _longest = 0;

  void drag(bool active, int now) {
    if (active == (_lastDragFrame != null)) return;
    if (active) {
      _dragStart = _dragEnd = now;
      _lastDragFrame = now;
      _updates = _longest = 0;
      _gaps.clear();
    } else {
      _dragEnd = now;
      _recordGap(now - _lastDragFrame!);
      _lastDragFrame = null;
    }
  }

  void _recordGap(int gap) {
    if (gap > _longest) _longest = gap;
    if (gap <= 0) return;
    if (_gaps.length == capacity) _gaps.removeFirst();
    _gaps.add(gap);
  }

  void changedImage(int now) {
    final previous = _lastDragFrame;
    if (previous == null) return;
    _recordGap(now - previous);
    _lastDragFrame = _dragEnd = now;
    _updates++;
  }

  String get _dragSummary {
    final elapsed = _dragEnd - _dragStart;
    if (elapsed < 250) return '';
    final fps = (_updates * 1000 / elapsed).toStringAsFixed(1);
    return '最近拖动  $fps 次画面更新/秒   最长间隔 $_longest ms\n'
        '更新间隔  ${_percentiles(_gaps)}（含按住停留）\n';
  }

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

  void directAck(int ms) {
    if (_direct.length == capacity) _direct.removeFirst();
    _direct.add(ms);
  }

  String _percentiles(Iterable<int> values) {
    final sorted = values.toList()..sort();
    if (sorted.isEmpty) return '暂无样本';
    int p(int percent) => sorted[(percent * sorted.length - 1) ~/ 100];
    return 'P50 ${p(50)} ms   P95 ${p(95)} ms';
  }

  final _stages = Queue<(int, int, int)>();
  void pipeline(int receiveUs, int decodeUs, int totalUs) {
    if (_stages.length == capacity) _stages.removeFirst();
    _stages.add((
      (receiveUs / 1000).round(),
      (decodeUs / 1000).round(),
      ((totalUs - receiveUs - decodeUs).clamp(0, totalUs) / 1000).round(),
    ));
  }

  String get summary {
    final elapsed = _frames.isEmpty ? 0 : _frames.last.end - _start;
    final rate = elapsed <= 0
        ? '—'
        : (_bytes * 1000 / 1024 / elapsed).toStringAsFixed(1);
    final direct = _direct.isEmpty
        ? ''
        : '独立输入到远端确认  ${_percentiles(_direct)}（${_direct.length} 次）\n';
    final painted = _acks.isEmpty && _direct.isNotEmpty
        ? ''
        : '输入入队到确认帧绘制  ${_percentiles(_acks)}\n';
    final stages = _stages.isEmpty
        ? ''
        : '变化帧 · 读取等待  ${_percentiles(_stages.map((v) => v.$1))}\n'
              '解码校验  ${_percentiles(_stages.map((v) => v.$2))}\n'
              '图像准备  ${_percentiles(_stages.map((v) => v.$3))}\n';
    return '请求到解码完成  ${_percentiles(_frames.map((f) => f.ms))}\n'
        '$stages$direct$painted$_dragSummary'
        '最近 ${_frames.length} 帧  $rate KiB/s   输入确认 $responses 次';
  }
}
