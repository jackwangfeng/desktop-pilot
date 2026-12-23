import 'dart:async';
import 'package:flutter/widgets.dart';

typedef PreviewRegion = ({Rect source, Offset delta});

/// Presentation only. Neither the decoder's reference nor input coordinates
/// are changed. A CopyRect is evidence of movement, not a window boundary.
class DragPreview extends ValueNotifier<PreviewRegion?> {
  DragPreview() : super(null);
  Offset? _pointer, _confirmed, _direction;
  Rect? _region;
  Timer? _expiry;
  int _matches = 0;

  void clear() {
    _expiry?.cancel();
    _region = null;
    _direction = _confirmed = _pointer = null;
    _matches = 0;
    value = null;
  }

  void start(Offset point) {
    clear();
    _pointer = _confirmed = point;
  }

  static double dot(Offset a, Offset b) => a.dx * b.dx + a.dy * b.dy;

  void move(Offset point) {
    final old = _pointer;
    if (old == null) return;
    if (_direction != null &&
        dot(point - old, _direction!) < -2 * _direction!.distance) {
      clear();
      return;
    }
    _pointer = point;
    _show();
  }

  // Two overlapping copies can belong to independent windows or scrolling
  // content. Require the same footprint and a stable direction of travel.
  bool _continues(Rect rect, Offset shift) {
    final previous = _region;
    final direction = _direction;
    if (previous == null || direction == null) return true;
    final overlap = rect.intersect(previous);
    if (overlap.isEmpty) return false;
    final area = overlap.width * overlap.height;
    return area >= .8 * previous.width * previous.height &&
        area >= .8 * rect.width * rect.height &&
        dot(shift, direction) >= .85 * shift.distance * direction.distance;
  }

  void observe(List<int>? copy, Size screen) {
    if (_pointer == null) return;
    if (copy == null || copy.length != 6) {
      if (_matches > 0) clear();
      return;
    }
    final rect = Rect.fromLTWH(
      copy[0].toDouble(),
      copy[1].toDouble(),
      copy[4].toDouble(),
      copy[5].toDouble(),
    );
    final shift = Offset(
      (copy[2] - copy[0]).toDouble(),
      (copy[3] - copy[1]).toDouble(),
    );
    final dst = rect.shift(shift);
    final prior = _confirmed!;
    final remaining = _pointer! - prior;
    final bounds = Offset.zero & screen;
    if (rect.width < 120 ||
        rect.height < 64 ||
        rect.width * rect.height > screen.width * screen.height * .85 ||
        rect.intersect(bounds) != rect ||
        dst.intersect(bounds) != dst ||
        !rect.contains(prior) ||
        shift.distance < 1 ||
        shift.distance > 96 ||
        dot(remaining, shift) < remaining.distance * shift.distance * .85 ||
        !_continues(rect, shift)) {
      clear();
      return;
    }
    _matches++;
    _confirmed = prior + shift;
    _direction = shift;
    _region = dst;
    _expiry?.cancel();
    _expiry = Timer(const Duration(milliseconds: 65), clear);
    _show();
  }

  void _show() {
    if (_matches < 2) return;
    final delta = _pointer! - _confirmed!;
    final dir = _direction!;
    if (delta.distance < 2 ||
        delta.distance > 96 ||
        dot(delta, dir) < delta.distance * dir.distance * .9) {
      value = null;
      return;
    }
    // A slow moving window should not jump by the full pointer lead.
    // Limit the hint to three observed steps and the absolute pixel cap.
    final limit = (dir.distance * 3).clamp(2.0, 32.0);
    final offset = delta.distance <= limit
        ? delta
        : delta * (limit / delta.distance);
    value = (source: _region!, delta: offset);
  }

  @override
  void dispose() {
    _expiry?.cancel();
    super.dispose();
  }
}

class PreviewLayer extends StatelessWidget {
  const PreviewLayer({
    super.key,
    required this.preview,
    required this.texture,
    required this.remote,
    required this.dest,
  });
  final DragPreview preview;
  final int texture;
  final Size remote;
  final Rect dest;
  @override
  Widget build(BuildContext context) => IgnorePointer(
    child: ValueListenableBuilder<PreviewRegion?>(
      valueListenable: preview,
      builder: (_, region, child) {
        if (region == null) return const SizedBox.shrink();
        final sx = dest.width / remote.width, sy = dest.height / remote.height;
        final r = region.source;
        final dx = region.delta.dx * sx, dy = region.delta.dy * sy;
        return Stack(
          clipBehavior: Clip.hardEdge,
          children: [
            Positioned(
              left: r.left * sx + dx,
              top: r.top * sy + dy,
              width: r.width * sx,
              height: r.height * sy,
              child: ClipRect(
                child: OverflowBox(
                  alignment: Alignment.topLeft,
                  minWidth: dest.width,
                  maxWidth: dest.width,
                  minHeight: dest.height,
                  maxHeight: dest.height,
                  child: Transform.translate(
                    offset: Offset(-r.left * sx, -r.top * sy),
                    child: child,
                  ),
                ),
              ),
            ),
          ],
        );
      },
      child: Texture(textureId: texture, filterQuality: FilterQuality.low),
    ),
  );
}
