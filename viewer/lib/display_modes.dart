import 'dart:ui' show Size;

typedef Resolution = (int, int);

String dimensions(Resolution size) => '${size.$1} × ${size.$2}';

enum DisplayOutput { system, headless, virtualMonitor, virtualAdapter }

class DisplayModes {
  final DisplayOutput output;
  final Resolution current, original, pixels;
  final List<Resolution> modes;
  const DisplayModes(
    this.current,
    this.original,
    this.pixels,
    this.modes, {
    this.output = DisplayOutput.system,
  });

  static DisplayModes? parse(Object? value) {
    if (value is! Map) return null;
    Resolution? pair(Object? v) => switch (v) {
      [int w, int h] when w > 0 && h > 0 && w <= 8192 && h <= 8192 => (w, h),
      _ => null,
    };
    final current = pair(value['current']);
    final original = pair(value['original']);
    final sizes = value['modes'];
    if (current == null ||
        original == null ||
        sizes is! List ||
        sizes.length > 64) {
      return null;
    }
    final modes = <Resolution>{current};
    for (final size in sizes) {
      final r = pair(size);
      if (r == null) return null;
      modes.add(r);
    }
    final sorted = modes.toList()
      ..sort(
        (a, b) => b.$1 != a.$1 ? b.$1.compareTo(a.$1) : b.$2.compareTo(a.$2),
      );
    return DisplayModes(
      current,
      original,
      pair(value['pixels']) ?? current,
      sorted,
      output: switch (value['output']) {
        'headless' => DisplayOutput.headless,
        'virtualMonitor' => DisplayOutput.virtualMonitor,
        'virtualAdapter' => DisplayOutput.virtualAdapter,
        _ => DisplayOutput.system,
      },
    );
  }

  Resolution closest(Size screen) {
    double cost(Resolution r) {
      final x = r.$1 / screen.width - 1, y = r.$2 / screen.height - 1;
      return x * x + y * y;
    }

    return modes.reduce((a, b) => cost(a) <= cost(b) ? a : b);
  }
}
