// Run only in the isolated macOS test runner from scripts/bench-texture.sh.
import 'dart:ffi';
import 'dart:io';
import 'dart:typed_data';
import 'dart:ui' as ui;
import 'package:flutter/widgets.dart';
import 'package:pilot_viewer/client_raw.dart';
import 'package:pilot_viewer/texture_native.dart';

void main() async {
  WidgetsFlutterBinding.ensureInitialized();
  const w = 1920, h = 1200;
  final lib = DynamicLibrary.process();
  final p = lib
      .lookupFunction<
        Pointer<Uint8> Function(IntPtr),
        Pointer<Uint8> Function(int)
      >('malloc')(w * h * 4);
  final rgba = p.asTypedList(w * h * 4);
  rgba.buffer.asUint32List().fillRange(0, w * h, 0xff302010);
  final surface = DesktopTexture();
  final view = ValueNotifier<Widget>(const SizedBox.shrink());
  runApp(
    ValueListenableBuilder<Widget>(
      valueListenable: view,
      builder: (_, child, _) => child,
    ),
  );
  final log = File(Platform.environment['PILOT_BENCH_LOG']!);
  try {
    await Future<void>.delayed(const Duration(milliseconds: 350));
    for (final texture in [false, true, true, false]) {
      final times = <int>[];
      ui.Image? prior;
      for (var i = 0; i < 75; i++) {
        rgba[i * 4] = i;
        final watch = Stopwatch()..start();
        final id = texture ? surface.present(p, w, h, 'patch', null) : null;
        if (texture && id == null) {
          throw StateError('native texture unavailable');
        }
        final frame = DecodedFrame(
          texture ? Uint8List(0) : rgba,
          w,
          h,
          i,
          0,
          0,
          'Bench',
          'patch',
          textureId: id,
        );
        final image = frame.image == null ? null : await frame.image!;
        if (i >= 10) times.add(watch.elapsedMicroseconds);
        if (!texture || i == 0) {
          view.value = texture
              ? Texture(textureId: id!)
              : RawImage(image: image);
        }
        await Future<void>.delayed(const Duration(milliseconds: 16));
        prior?.dispose();
        prior = image;
      }
      view.value = const SizedBox.shrink();
      await WidgetsBinding.instance.endOfFrame;
      prior?.dispose();
      surface.close();
      times.sort();
      log.writeAsStringSync(
        'texture=$texture n=${times.length} median_us=${times[32]} p95_us=${times[61]}\n',
        mode: FileMode.append,
      );
    }
    log.writeAsStringSync('PASS\n', mode: FileMode.append);
  } catch (e, st) {
    log.writeAsStringSync('FAIL $e $st\n', mode: FileMode.append);
  } finally {
    lib.lookupFunction<
      Void Function(Pointer<Uint8>),
      void Function(Pointer<Uint8>)
    >('free')(p);
    exit(0);
  }
}
