import 'dart:convert';
import 'dart:io';

import 'package:crypto/crypto.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:pilot_viewer/update_release.dart';

void main() {
  const version = '0.17.0';
  const installed = '0.16.9';
  const target = UpdateTarget.windows;
  final name = target.filename(version);
  final bytes = utf8.encode('mock update package');
  late Directory dir;
  late List<int> data;
  late List<int> package;
  late List<String> requests;

  List<int> manifest({
    String v = version,
    int build = 80,
    String? hash,
    String signature = 'test',
    String? filename,
    int? size,
  }) {
    final raw = jsonEncode({
      'schema': 1,
      'app': 'DesktopPilot',
      'version': v,
      'build': build,
      'files': {
        filename ?? target.filename(v): {
          'sha256': hash ?? sha256.convert(bytes).toString(),
          'bytes': size ?? bytes.length,
        },
      },
    });
    return utf8.encode(
      jsonEncode({
        'signature': signature,
        'payload': base64.encode(utf8.encode(raw)),
      }),
    );
  }

  UpdateStore store({UpdateTarget platform = target}) => UpdateStore(
    dir,
    platform,
    verify: (_, signature) => signature == 'test',
    fetch: (path) async* {
      requests.add(path);
      if (path == 'desktop-pilot-update.json') {
        yield data;
      } else {
        expect(path, name);
        yield package.sublist(0, 2);
        yield package.sublist(2);
      }
    },
  );

  setUp(() {
    dir = Directory.systemTemp.createTempSync();
    data = manifest();
    package = bytes;
    requests = [];
  });
  tearDown(() => dir.deleteSync(recursive: true));

  test(
    'default checks at startup, downloads only on demand and remembers preferences',
    () async {
      final update = store();
      expect(update.due, isTrue);
      expect(update.download, isFalse);
      final release = await update.check(installed, 79);
      expect(release?.name, name);
      expect(requests, ['desktop-pilot-update.json']);
      expect(update.due, isFalse);
      update.configure(download: true);
      expect((store()..load()).download, isTrue);
      update.configure(automatic: false);
      final restarted = store()..load();
      expect(restarted.automatic, isFalse);
      expect(restarted.download, isFalse);
      expect(restarted.due, isFalse);
      expect(await restarted.check(version, 80), isNull);
    },
  );

  test('signed platform, size, schema and version boundaries', () async {
    for (final invalid in [
      manifest(signature: 'wrong'),
      manifest(filename: '../$name'),
      manifest(hash: 'short'),
      manifest(v: '../0.17.0'),
      manifest(size: 0),
      manifest(size: 1 << 30),
      List<int>.filled(16385, 1),
    ]) {
      data = invalid;
      await expectLater(store().check(installed, 79), throwsFormatException);
    }
    data = manifest();
    await expectLater(
      store(platform: UpdateTarget.mac).check(installed, 79),
      throwsFormatException,
    );
    data = manifest(filename: UpdateTarget.mac.filename(version));
    expect(
      (await store(platform: UpdateTarget.mac).check(installed, 79))!.name,
      'DesktopPilot-macOS-arm64-0.17.0.dmg',
    );
  });

  test(
    'no rollback against installed or previously observed release',
    () async {
      await expectLater(store().check('0.17.1', 81), throwsFormatException);
      await expectLater(store().check('0.16.8', 82), throwsFormatException);
      await store().check(installed, 79);
      for (final invalid in [
        manifest(v: '0.16.10', build: 79),
        manifest(hash: '1' * 64),
        manifest(v: '0.17.1'),
        manifest(build: 81),
        manifest(build: 78),
      ]) {
        data = invalid;
        await expectLater(store().check(installed, 77), throwsFormatException);
      }
      data = manifest(v: '0.17.1', build: 81);
      expect((await store().check(installed, 79))!.version, '0.17.1');
    },
  );

  test(
    'reject incomplete, altered and oversized files, recheck cache, never use stale versions',
    () async {
      final update = store();
      final release = (await update.check(installed, 79))!;
      for (final invalid in [
        bytes.sublist(1),
        [1, ...bytes.sublist(1)],
        [...bytes, 0],
      ]) {
        package = invalid;
        await expectLater(update.package(release), throwsFormatException);
        expect(dir.listSync().map((f) => f.path), [
          '${dir.path}/settings.json',
        ]);
      }
      package = bytes;
      final file = await update.package(release);
      requests.clear();
      await update.package(release);
      expect(requests, isEmpty);
      await file.writeAsBytes([2, ...bytes.sublist(1)]);
      await update.package(release);
      expect(requests, [name]);
      expect(await file.readAsBytes(), bytes);
      data = manifest(v: '0.18.0', build: 83);
      await store().check(installed, 79);
      await expectLater(update.package(release), throwsFormatException);
    },
  );
}
