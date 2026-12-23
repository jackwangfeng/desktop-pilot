import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:pilot_viewer/drag_preview.dart';

void main() {
  const screen = Size(1000, 700);
  DragPreview preview() {
    final p = DragPreview();
    addTearDown(p.dispose);
    p.start(const Offset(100, 80));
    p.move(const Offset(180, 80));
    p.observe([50, 50, 60, 50, 500, 300], screen);
    expect(p.value, isNull);
    p.observe([60, 50, 70, 50, 500, 300], screen);
    expect(p.value!.delta, const Offset(30, 0));
    return p;
  }

  testWidgets('short bounded lead expires even without another frame', (
    tester,
  ) async {
    final p = preview();
    await tester.pump(const Duration(milliseconds: 66));
    expect(p.value, isNull);
  });
  test(
    'reverse, missing copy, size mismatch and unrelated regions cancel it',
    () {
      final p = preview();
      p.move(const Offset(164, 80));
      expect(p.value, isNull);
      for (final copy in [
        null,
        [0, 0, 100, 0, 500, 300],
        [550, 50, 560, 50, 200, 300],
        [70, 50, 80, 50, 1800, 300],
      ]) {
        final q = preview();
        q.observe(copy, screen);
        expect(q.value, isNull);
      }
    },
  );
  test('actual motion catches up and stops projecting', () {
    final p = preview();
    p.observe([70, 50, 130, 50, 500, 300], screen);
    expect(p.value, isNull);
    p.clear();
    p.move(const Offset(200, 80));
    expect(p.value, isNull);
  });
  test('a resized region cannot inherit the last projection', () {
    final p = preview();
    p.observe([70, 50, 80, 50, 150, 100], screen);
    expect(p.value, isNull);
  });
  test('slow movement has a proportional cap, fast movement stays bounded', () {
    final p = preview();
    p.observe([70, 50, 72, 50, 500, 300], screen);
    expect(p.value!.delta, const Offset(6, 0));
    p.observe([72, 50, 87, 50, 500, 300], screen);
    expect(p.value!.delta, const Offset(32, 0));
  });
}
