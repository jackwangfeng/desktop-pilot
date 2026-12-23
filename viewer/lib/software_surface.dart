import 'dart:ui' as ui;

// The decoder owns a complete validated desktop. Keep a single base plus
// one replacement rectangle, never a chain of images from earlier frames.
class SoftwareDamage {
  int _width = 0, _height = 0;
  ui.Rect? _pending;

  void reset() {
    _width = _height = 0;
    _pending = null;
  }

  ui.Rect? update(int width, int height, String kind, List? damage) {
    if (kind == 'same') return null;
    if (damage case [int l, int t, int r, int b]
        when kind == 'patch' &&
            _width == width &&
            _height == height &&
            l >= 0 &&
            t >= 0 &&
            r <= width &&
            b <= height &&
            l < r &&
            t < b) {
      final rect = ui.Rect.fromLTRB(
        l.toDouble(),
        t.toDouble(),
        r.toDouble(),
        b.toDouble(),
      );
      final union = _pending?.expandToInclude(rect) ?? rect;
      // Keep a sampling border for bilinear filtering. Rebase for widely
      // separated changes where packing would cost more than a full snapshot.
      // Align the mip levels with those of the full image for fit-to-view.
      final area = ui.Rect.fromLTRB(
        ((union.left.toInt() - 4) & ~7).toDouble(),
        ((union.top.toInt() - 4) & ~7).toDouble(),
        ((union.right.toInt() + 11) & ~7).toDouble(),
        ((union.bottom.toInt() + 11) & ~7).toDouble(),
      ).intersect(ui.Rect.fromLTWH(0, 0, width.toDouble(), height.toDouble()));
      if (area.width * area.height * 3 <= width * height) {
        _pending = union;
        return area;
      }
    }
    _width = width;
    _height = height;
    _pending = null;
    return null;
  }
}

class SoftwarePatch {
  final ui.Image image;
  final ui.Rect area;
  const SoftwarePatch(this.image, this.area);

  SoftwarePatch clone() => SoftwarePatch(image.clone(), area);

  void paint(
    ui.Canvas canvas,
    ui.Rect dst,
    int width,
    int height,
    ui.Paint paint,
  ) {
    canvas.save();
    canvas.translate(dst.left, dst.top);
    canvas.scale(dst.width / width, dst.height / height);
    // Only the interior needs replacing. Sample the extra border, but
    // never expose a filtered edge against stale pixels from the base.
    canvas.clipRect(
      ui.Rect.fromLTRB(
        area.left == 0 ? 0 : area.left + 1,
        area.top == 0 ? 0 : area.top + 1,
        area.right == width ? area.right : area.right - 1,
        area.bottom == height ? area.bottom : area.bottom - 1,
      ),
      doAntiAlias: false,
    );
    canvas.drawImage(image, area.topLeft, paint);
    canvas.restore();
  }
}
