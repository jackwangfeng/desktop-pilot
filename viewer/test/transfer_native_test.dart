import 'dart:typed_data';
import 'package:flutter_test/flutter_test.dart';
import 'package:pilot_viewer/transfer_native.dart';

void main() {
  test('clipboard PNG dimensions are bounded before starting the decoder', () {
    final bytes = Uint8List(33);
    final header = ByteData.sublistView(bytes)
      ..setUint32(0, 0x89504e47)
      ..setUint32(4, 0x0d0a1a0a)
      ..setUint32(8, 13)
      ..setUint32(12, 0x49484452)
      ..setUint32(16, 4096)
      ..setUint32(20, 4096);
    expect(validPngHeader(bytes), isTrue);
    expect(validPngHeader(bytes.sublist(0, 32)), isFalse);
    for (final width in [0, 4097, 0xffffffff]) {
      header.setUint32(16, width);
      expect(validPngHeader(bytes), isFalse);
    }
    header
      ..setUint32(20, 1)
      ..setUint32(16, 16385);
    expect(validPngHeader(bytes), isFalse);
    header
      ..setUint32(16, 1)
      ..setUint32(12, 0);
    expect(validPngHeader(bytes), isFalse);
  });
}
