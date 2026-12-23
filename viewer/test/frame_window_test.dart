import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:pilot_viewer/frame_window.dart';

void main() {
  StreamIterator<Uint8List> stream(List<String> parts) => StreamIterator(
    Stream.fromIterable(parts.map((s) => Uint8List.fromList(utf8.encode(s)))),
  );
  Future<String> read(
    FrameWindow window,
    StreamIterator<Uint8List> input,
    bool paired,
  ) async {
    final bytes = BytesBuilder();
    await window.read(input, 4, bytes.add, firstOfPair: paired);
    return utf8.decode(bytes.takeBytes());
  }

  test(
    'skip near-instant pulls and avoid timing a buffered push as a pull',
    () async {
      final window = FrameWindow();
      expect(window.canBurst(2048, 3), isFalse);
      expect(window.canBurst(2048, 7), isFalse);
      final chunks = stream(['a\nb\n']);
      await read(window, chunks, true);
      expect(window.canBurst(2048, 9), isTrue);
      await read(window, chunks, false);
      expect(window.canBurst(2048, 0), isTrue);
    },
  );
  test(
    'a pair survives every TCP split, even two complete lines in one chunk',
    () async {
      const wire = '1234\n5678\n';
      for (var i = 0; i <= wire.length; i++) {
        final window = FrameWindow();
        final chunks = stream([
          wire.substring(0, i),
          wire.substring(i),
          'more\n',
        ]);
        expect(await read(window, chunks, true), '1234');
        expect(await read(window, chunks, false), '5678');
        expect(await read(window, chunks, false), 'more');
      }
    },
  );
  test(
    'truncation, third reply and excess per-frame data fail closed',
    () async {
      for (final data in [
        ['a\nb\nc\n'],
        ['a\nb'],
        ['a\n12', '345\n'],
      ]) {
        final window = FrameWindow();
        final chunks = stream(data);
        expect(await read(window, chunks, true), 'a');
        await expectLater(read(window, chunks, false), throwsFormatException);
      }
      for (final data in [
        ['a\nb\n'],
        ['12345\n'],
      ]) {
        await expectLater(
          read(FrameWindow(), stream(data), false),
          throwsFormatException,
        );
      }
    },
  );
  test(
    'large replies or 40ms service time suppress bursts and then recover',
    () {
      for (final sample in [(524289, 2), (1024, 40)]) {
        final w = FrameWindow();
        expect(w.canBurst(1024, 6), isFalse);
        expect(w.canBurst(1024, 5), isTrue);
        expect(w.canBurst(sample.$1, sample.$2), isFalse);
        for (var i = 0; i < 7; i++) {
          expect(w.canBurst(1024, 5), isFalse);
        }
        expect(w.canBurst(1024, 5), isTrue);
        expect(w.canBurst(100, 5), isFalse);
      }
    },
  );
  test(
    'one duplicate never queues more work and slow decode drains the queue',
    () {
      final w = FrameWindow();
      expect(w.canBurst(2048, 10), isFalse);
      expect(w.canBurst(2048, 10), isTrue);
      expect(w.canBurst(400, 2, duplicate: true), isFalse);
      expect(w.canBurst(2048, 10), isTrue);
      expect(w.canBurst(2048, 21, decodeMs: 17), isFalse);
      expect(w.canBurst(2048, 10), isFalse);
    },
  );
}
