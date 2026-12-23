import 'dart:ui';
import 'package:flutter_test/flutter_test.dart';
import 'package:pilot_viewer/motion_surface.dart';

void main() {
  const bounds = Rect.fromLTWH(16, 70, 800, 420);
  final calls = <(int, Rect, Offset?)>[];
  late MotionSurface surface;
  setUp(() {
    calls.clear();
    surface = MotionSurface((id, r, s) => calls.add((id, r, s)));
  });
  tearDown(() => surface.clear());

  testWidgets('isolated changes never cover Flutter, idle releases the child', (
    tester,
  ) async {
    surface.update(0, 7, bounds, null);
    surface.update(200, 7, bounds, null);
    expect(calls, isEmpty);
    surface.update(220, 7, bounds, null);
    surface.update(250, 7, bounds, null);
    expect(calls, [(7, bounds, null)]);
    await tester.pump(const Duration(milliseconds: 151));
    expect(calls.last.$1, -1);
    expect(surface.active, isFalse);
  });

  testWidgets(
    'texture, geometry and viewport changes invalidate the previous region',
    (tester) async {
      const offset = Offset(14, 23);
      surface.update(0, 7, bounds, offset);
      surface.update(10, 7, bounds, offset);
      expect(calls.single, (7, bounds, offset));
      surface.update(20, 7, bounds, Offset.zero);
      expect(calls.last.$1, -1);
      surface.update(30, 7, bounds, Offset.zero);
      expect(calls.last.$3, Offset.zero);
      surface.update(40, 8, bounds, Offset.zero);
      expect(surface.active, isFalse);
      surface.update(50, 8, bounds, Offset.zero);
      surface.update(60, 8, bounds.shift(offset), Offset.zero);
      expect(surface.active, isFalse);
      surface.clear();
    },
  );

  testWidgets(
    'pause and menu dismissal require new samples before reactivation',
    (tester) async {
      surface.update(0, 7, bounds, null);
      surface.update(10, 7, bounds, null);
      surface.clear();
      surface.clear();
      surface.update(20, 7, bounds, null);
      expect(calls.map((c) => c.$1), [7, -1]);
      await tester.pump(const Duration(milliseconds: 200));
      expect(calls.length, 2);
    },
  );
}
