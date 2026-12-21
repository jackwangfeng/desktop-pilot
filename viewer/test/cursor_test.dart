import 'package:flutter_test/flutter_test.dart';
import 'package:pilot_viewer/cursor_native.dart';

void main() {
  test('cursor tracks shape, hotspot, omission and explicit reset', () {
    final cache = CursorCache();
    final shape = cache.update([2, 1, 1, 0, 'AAAA//////8=']);
    expect(shape?.x, 1);
    expect(shape?.bgra.length, 8);
    expect(cache.update(null), same(shape));
    expect(cache.update([]), isNull);
    expect(cache.update(null), isNull);
    for (final bad in [
      [1, 1, 1, 0, 'AAAA/w=='],
      [1, 1, 0, 0, 'bad'],
      [0, 1, 0, 0, ''],
      [97, 1, 0, 0, 'AAAA/w=='],
    ]) {
      expect(cache.update(bad), isNull);
    }
  });
}
