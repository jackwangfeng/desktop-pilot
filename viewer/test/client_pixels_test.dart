import 'dart:typed_data';
import 'package:flutter_test/flutter_test.dart';
import 'package:pilot_viewer/client_raw.dart';

void main() {
  test(
    'pixel snapshot survives immediate reuse of the native buffer',
    () async {
      final bytes = Uint8List.fromList([12, 34, 56, 255]);
      DecodedFrame make(String kind) =>
          DecodedFrame(bytes, 1, 1, 1, 0, 1, 'demo', kind);
      final first = make('full');
      bytes[0] = 99;
      final second = make('patch');
      bytes.fillRange(0, 4, 0);
      expect(make('same').image, isNull);
      for (final (frame, red) in [(first, 12), (second, 99)]) {
        final image = await frame.image!;
        try {
          expect((await image.toByteData())!.buffer.asUint8List(), [
            red,
            34,
            56,
            255,
          ]);
        } finally {
          image.dispose();
        }
      }
    },
  );
}
