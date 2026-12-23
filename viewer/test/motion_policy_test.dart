import 'package:flutter_test/flutter_test.dart';
import 'package:pilot_viewer/motion_policy.dart';

void main() {
  late MotionPolicy policy;
  setUp(() => policy = MotionPolicy());
  void frames(
    String kind,
    int count,
    int ms, {
    int bytes = 100000,
    bool avc = true,
  }) {
    for (var i = 0; i < count; i++) {
      policy.observe(kind, bytes, ms, supportsAvc: avc);
    }
  }

  String? mode() => policy.choice(supportsAvc: true);
  test('isolated or small updates do not trigger video', () {
    frames('mjpeg', 2, 25);
    expect(mode(), isNull);
    frames('patch', 1, 40);
    frames('mjpeg', 8, 30, bytes: 5000);
    expect(mode(), isNull);
    frames('mjpeg', 3, 24);
    expect(mode(), 'avc');
    frames('h264', 12, 15);
    expect(mode(), 'avc');
    frames('patch', 1, 8);
    expect(mode(), isNull);
  });
  test('unavailable or costly hardware backs off, compact JPEG recovers', () {
    frames('mjpeg', 3, 25);
    frames('mjpeg', 3, 28);
    expect(mode(), 'compact');
    frames('mjpeg', 8, 10);
    expect(mode(), isNull);
    frames('mjpeg', 3, 25);
    expect(mode(), 'compact');
  });
  test('decoder slowdown wins over smaller bytes', () {
    frames('mjpeg', 3, 25);
    frames('h264', 6, 30, bytes: 10000);
    expect(mode(), 'compact');
  });
  test('never request AVC when not negotiated', () {
    frames('mjpeg', 3, 30, avc: false);
    expect(mode(), 'compact');
  });
  test('duplicate compositor frames do not cancel a warm video preview', () {
    for (var i = 0; i < 3; i++) {
      frames('mjpeg', 1, 25);
      frames('same', 1, 2, bytes: 260);
    }
    expect(mode(), 'avc');
    frames('patch', 1, 5);
    expect(mode(), isNull);
  });
}
