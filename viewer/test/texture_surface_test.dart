import 'package:flutter_test/flutter_test.dart';
import 'package:pilot_viewer/client.dart';
import 'package:pilot_viewer/display_modes.dart';

void main() {
  PilotFrame frame(
    int seq, {
    bool control = true,
    int? texture = 2,
    int width = 1920,
  }) => PilotFrame(
    null,
    seq,
    'desktop',
    'patch',
    0,
    100,
    2,
    desktop: true,
    control: control,
    instant: true,
    textureId: texture,
    textureWidth: width,
    textureHeight: 1080,
    displayModes: DisplayModes(
      (width, 1080),
      (width, 1080),
      (width, 1080),
      [(width, 1080)],
    ),
  );

  test(
    'external frame updates bypass the HUD only for the same surface and permissions',
    () {
      final base = frame(1);
      expect(base.sameSurface(frame(2)), isTrue);
      expect(base.sameSurface(frame(2, control: false)), isFalse);
      expect(base.sameSurface(frame(2, texture: 3)), isFalse);
      expect(base.sameSurface(frame(2, width: 1280)), isFalse);
      expect(base.sameSurface(frame(2, texture: null)), isFalse);
    },
  );
}
