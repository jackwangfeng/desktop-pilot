import 'dart:typed_data';
import 'dart:ui' as ui;
import 'package:flutter_test/flutter_test.dart';
import 'package:pilot_viewer/client_raw.dart';
import 'package:pilot_viewer/software_surface.dart';

void main() {
  test('changed bounds survive unchanged frames and require a valid base', () {
    final damage = SoftwareDamage();
    ui.Rect? next(List? r, {String kind = 'patch', int w = 100}) =>
        damage.update(w, 100, kind, r);
    expect(next([1, 1, 2, 2]), isNull);
    expect(next([1, 1, 2, 2]), const ui.Rect.fromLTRB(0, 0, 8, 8));
    expect(next(null, kind: 'same'), isNull);
    expect(next([20, 20, 21, 21]), const ui.Rect.fromLTRB(0, 0, 32, 32));
    expect(next([98, 98, 100, 100]), isNull);
    expect(next([98, 98, 100, 100]), const ui.Rect.fromLTRB(88, 88, 100, 100));
    for (final bad in [
      null,
      [],
      [-1, 0, 1, 1],
      [0, 0, 1, 101],
      [3, 2, 3, 5],
      [1, 'x', 2, 4],
    ]) {
      expect(next(bad), isNull);
      expect(next([10, 10, 12, 12]), const ui.Rect.fromLTRB(0, 0, 16, 16));
    }
    expect(next([1, 1, 2, 2], kind: 'full'), isNull);
    expect(next([1, 1, 2, 2], w: 101), isNull);
    expect(next([1, 1, 2, 2], kind: 'h264'), isNull);
    damage.reset();
    expect(next([1, 1, 2, 2]), isNull);
  });

  test(
    'cropped snapshot matches a full desktop after moves and source reuse',
    () async {
      const w = 96, h = 64;
      final bytes = Uint8List(w * h * 4);
      final damage = SoftwareDamage();
      Future<ui.Image> snapshot(ui.Rect? rect) => DecodedFrame(
        bytes,
        w,
        h,
        1,
        0,
        1,
        'test',
        rect == null ? 'full' : 'patch',
        region: rect,
      ).image!;
      for (int i = 0; i < w * h; i++) {
        bytes[i * 4] = i % 241;
        bytes[i * 4 + 1] = i % 103;
        bytes[i * 4 + 3] = 255;
      }
      final background = Uint8List.fromList(bytes);
      final base = await snapshot(damage.update(w, h, 'full', null));
      addTearDown(base.dispose);
      var previous = 0;
      for (final x in [0, 9, 26, 13, 0]) {
        bytes.setAll(0, background);
        for (int y = 0; y < 15; y++) {
          for (int col = x; col < x + 8; col++) {
            bytes[(y * w + col) * 4 + 2] = 246;
          }
        }
        final rect = damage.update(w, h, 'patch', [
          x < previous ? x : previous,
          0,
          (x > previous ? x : previous) + 8,
          15,
        ])!;
        final ref = snapshot(null);
        final cropped = snapshot(rect);
        bytes.fillRange(0, bytes.length, 0);
        final expected = await ref;
        final patch = SoftwarePatch(await cropped, rect);
        addTearDown(expected.dispose);
        addTearDown(patch.image.dispose);
        Future<Uint8List> draw(
          ui.Image image,
          SoftwarePatch? layer,
          double scale,
        ) async {
          final recorder = ui.PictureRecorder();
          final canvas = ui.Canvas(recorder);
          final dst = ui.Rect.fromLTWH(0, 0, w * scale, h * scale);
          final paint = ui.Paint()
            ..filterQuality = scale < 0.5
                ? ui.FilterQuality.medium
                : scale < 1
                ? ui.FilterQuality.low
                : ui.FilterQuality.none;
          canvas.drawImageRect(
            image,
            const ui.Rect.fromLTWH(0, 0, 96, 64),
            dst,
            paint,
          );
          layer?.paint(canvas, dst, w, h, paint);
          final picture = recorder.endRecording();
          final output = await picture.toImage(
            (w * scale).round(),
            (h * scale).round(),
          );
          final rgba = await output.toByteData();
          output.dispose();
          picture.dispose();
          return rgba!.buffer.asUint8List();
        }

        for (final scale in [1.0, 2.0, 0.5, 0.75, 0.25]) {
          expect(
            await draw(base, patch, scale),
            await draw(expected, null, scale),
          );
        }
        previous = x;
      }
    },
  );
}
