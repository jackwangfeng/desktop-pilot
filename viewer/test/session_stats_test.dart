import 'package:flutter_test/flutter_test.dart';
import 'package:pilot_viewer/session_stats.dart';

void main() {
  test('only changed Flutter frames count during the last drag', () {
    final stats = SessionStats()..drag(true, 100);
    for (int t = 110; t <= 600; t += 10) {
      stats.drag(true, t);
      stats.frame(t, 300, 6);
      if (t % 50 == 0) stats.changedImage(t);
    }
    stats.drag(false, 600);
    stats.changedImage(700);
    expect(stats.summary, contains('20.0 次画面更新/秒'));
    expect(stats.summary, contains('最长间隔 50 ms'));
    stats.drag(true, 800);
    stats.drag(false, 1150);
    expect(stats.summary, contains('0.0 次画面更新/秒'));
    expect(stats.summary, contains('最长间隔 350 ms'));
  });
  test('direct input delivery is not counted as a painted frame', () {
    final stats = SessionStats()..directAck(3);
    expect(stats.summary, contains('独立输入到远端确认  P50 3 ms'));
    expect(stats.summary, isNot(contains('确认帧绘制')));
    expect(stats.responses, 1);
  });
  test('rolling stats exclude expired bytes and slow acknowledgements', () {
    final stats = SessionStats();
    expect(stats.summary, contains('暂无样本'));
    stats.frame(100, 999999, 9999);
    stats.ack(9999);
    for (int i = 1; i <= 120; i++) {
      stats.frame((i + 1) * 100, 1024, i);
      stats.ack(2 * i);
    }
    expect(stats.summary, contains('P50 60 ms   P95 114 ms'));
    expect(stats.summary, contains('P50 120 ms   P95 228 ms'));
    expect(stats.summary, contains('10.0 KiB/s'));
    expect(stats.responses, 120);
  });
  test(
    'pipeline splits receive, verified decode and presentation preparation',
    () {
      final s = SessionStats()..pipeline(6000, 3000, 11000);
      expect(s.summary, contains('读取等待  P50 6 ms'));
      expect(s.summary, contains('解码校验  P50 3 ms'));
      expect(s.summary, contains('图像准备  P50 2 ms'));
    },
  );
}
