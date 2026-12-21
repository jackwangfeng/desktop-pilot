import 'package:flutter_test/flutter_test.dart';
import 'package:pilot_viewer/session_stats.dart';

void main() {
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
}
