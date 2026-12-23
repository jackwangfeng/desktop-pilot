import 'dart:async';
import 'package:flutter_test/flutter_test.dart';
import 'package:pilot_viewer/resident_share.dart';

void main() {
  testWidgets(
    'delayed display recovery coalesces retries and stops on success',
    (t) async {
      final policy = ResidentShare()..arm();
      var calls = 0;
      Future<bool> attempt(int token) async => ++calls == 3;
      policy.retry(attempt, immediate: true);
      policy.retry(attempt);
      await t.pump(Duration.zero);
      expect(calls, 1);
      await t.pump(const Duration(seconds: 2));
      expect(calls, 2);
      await t.pump(const Duration(seconds: 4));
      expect(calls, 3);
      await t.pump(const Duration(minutes: 1));
      expect(calls, 3);
      policy.retry(attempt);
      policy.cancel();
      await t.pump(const Duration(minutes: 1));
      expect(calls, 3);
    },
  );
  testWidgets('manual stop during display enumeration vetoes late start', (
    t,
  ) async {
    final policy = ResidentShare()..arm();
    final pending = Completer<void>();
    var starts = 0, calls = 0;
    policy.retry((token) async {
      calls++;
      await pending.future;
      if (policy.current(token)) starts++;
      return false;
    }, immediate: true);
    await t.pump(Duration.zero);
    expect(calls, 1);
    policy.cancel();
    pending.complete();
    await t.pump(const Duration(minutes: 1));
    expect(starts, 0);
    expect(calls, 1);
  });
}
