import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:crypto/crypto.dart';

import 'local_request.dart';

const _limit = 16384;
const _maxPackage = 512 * 1024 * 1024;
const _feed = 'desktop-pilot-update.json';

enum UpdateTarget {
  windows('Windows-x64', 'zip'),
  mac('macOS-arm64', 'dmg');

  const UpdateTarget(this.tag, this.extension);
  final String tag, extension;
  String filename(String version) => 'DesktopPilot-$tag-$version.$extension';
}

typedef UpdateFetch = Stream<List<int>> Function(String name);
typedef SignatureCheck = bool Function(String payload, String signature);

bool _verify(String payload, String signature) =>
    nativeRequest('dp_update', 'verify', {
      'payload': payload,
      'signature': signature,
    })['verified'] ==
    true;

Stream<List<int>> _https(String name) async* {
  final client = HttpClient()..connectionTimeout = const Duration(seconds: 10);
  try {
    final request = await client
        .getUrl(Uri.https('desktop.zzss.fun', '/downloads/$name'))
        .timeout(const Duration(seconds: 12));
    request.followRedirects = false;
    request.headers.set('Cache-Control', 'no-cache');
    final response = await request.close().timeout(const Duration(seconds: 12));
    if (response.statusCode != HttpStatus.ok) {
      throw const HttpException('update unavailable');
    }
    yield* response.timeout(const Duration(seconds: 20));
  } finally {
    client.close(force: true);
  }
}

List<int> _version(String value) {
  if (!RegExp(
    r'^(0|[1-9]\d{0,5})\.(0|[1-9]\d{0,5})\.(0|[1-9]\d{0,5})$',
  ).hasMatch(value)) {
    throw const FormatException();
  }
  return value.split('.').map(int.parse).toList();
}

int _compare(String a, String b) {
  final x = _version(a), y = _version(b);
  for (var i = 0; i < 3; i++) {
    final delta = x[i].compareTo(y[i]);
    if (delta != 0) return delta;
  }
  return 0;
}

class UpdateRelease {
  const UpdateRelease._(
    this.version,
    this.build,
    this.name,
    this.size,
    this.hash,
  );
  final String version, name, hash;
  final int build, size;

  static UpdateRelease parse(
    List<int> data,
    UpdateTarget target,
    SignatureCheck verify,
  ) {
    if (data.length > _limit) throw const FormatException();
    final envelope = jsonDecode(utf8.decode(data));
    if (envelope case {
      'payload': String payload,
      'signature': String signature,
    }) {
      if (!verify(payload, signature)) throw const FormatException();
      final signed = jsonDecode(utf8.decode(base64Decode(payload)));
      if (signed case {
        'schema': 1,
        'app': 'DesktopPilot',
        'version': String version,
        'build': int build,
        'files': Map<String, dynamic> files,
      }) {
        _version(version);
        final name = target.filename(version);
        if (files[name] case {'bytes': int size, 'sha256': String hash}) {
          if (build > 0 &&
              size > 0 &&
              size <= _maxPackage &&
              RegExp(r'^[a-f0-9]{64}$').hasMatch(hash)) {
            return UpdateRelease._(version, build, name, size, hash);
          }
        }
      }
    }
    throw const FormatException();
  }
}

class UpdateStore {
  UpdateStore(
    this.dir,
    this.target, {
    this.fetch = _https,
    this.verify = _verify,
  });
  final Directory dir;
  final UpdateTarget target;
  final UpdateFetch fetch;
  final SignatureCheck verify;
  final _state = <String, dynamic>{};
  File get _file => File('${dir.path}/settings.json');

  bool get automatic => _state['automatic'] != false;
  bool get download => automatic && _state['download'] == true;
  bool get due {
    final now = DateTime.now().millisecondsSinceEpoch;
    final last = _state['checked'];
    return automatic &&
        (last is! int ||
            last > now ||
            now - last >= Duration.millisecondsPerDay);
  }

  void load() {
    if (!_file.existsSync()) return;
    if (_file.lengthSync() > 4096) throw const FormatException();
    final value = jsonDecode(_file.readAsStringSync());
    if (value is! Map<String, dynamic>) throw const FormatException();
    _state
      ..clear()
      ..addAll(value);
  }

  void _save(Map<String, dynamic> changes) {
    final next = {..._state, ...changes};
    dir.createSync(recursive: true);
    final temp = File('${_file.path}.$pid.tmp');
    temp.writeAsStringSync(jsonEncode(next), flush: true);
    temp.renameSync(_file.path);
    _state
      ..clear()
      ..addAll(next);
  }

  void configure({bool? automatic, bool? download}) {
    load();
    _save({
      'automatic': ?automatic,
      'download': automatic == false ? false : download ?? this.download,
    });
  }

  Future<UpdateRelease?> check(
    String installedVersion,
    int installedBuild,
  ) async {
    // Throttle startup attempts even when the service is unreachable.
    load();
    _save({'checked': DateTime.now().millisecondsSinceEpoch});
    final bytes = <int>[];
    await for (final chunk in fetch(_feed)) {
      if (bytes.length + chunk.length > _limit) throw const FormatException();
      bytes.addAll(chunk);
    }
    final release = UpdateRelease.parse(bytes, target, verify);
    // Neither the installed version nor the highest signed release seen on
    // this machine may go backwards. Published packages are immutable.
    load();
    final high = _state['build'];
    if (high is int) {
      final order = _compare(release.version, _state['version'] as String);
      if (release.build < high ||
          order < 0 ||
          (release.build == high &&
              (order != 0 || release.hash != _state['hash'])) ||
          (order == 0 && release.build != high)) {
        throw const FormatException();
      }
    }
    final cmp = _compare(release.version, installedVersion);
    if (cmp < 0 ||
        release.build < installedBuild ||
        (cmp == 0) != (release.build == installedBuild)) {
      throw const FormatException();
    }
    _save({
      'version': release.version,
      'build': release.build,
      'hash': release.hash,
      'checked': DateTime.now().millisecondsSinceEpoch,
    });
    return cmp > 0 ? release : null;
  }

  Future<bool> _matches(File file, UpdateRelease release) async {
    if (await FileSystemEntity.type(file.path, followLinks: false) !=
            FileSystemEntityType.file ||
        await file.length() != release.size) {
      return false;
    }
    return (await sha256.bind(file.openRead()).first).toString() ==
        release.hash;
  }

  Future<File> package(
    UpdateRelease release, {
    void Function(double)? progress,
  }) async {
    load();
    if (_state['build'] != release.build ||
        _state['hash'] != release.hash ||
        target.filename(release.version) != release.name) {
      throw const FormatException();
    }
    final file = File('${dir.path}/${release.name}');
    if (await _matches(file, release)) return file;
    final work = await dir.createTemp('incoming-');
    final partial = File('${work.path}/download');
    try {
      final out = await partial.open(mode: FileMode.write);
      try {
        var count = 0;
        await for (final chunk in fetch(release.name)) {
          count += chunk.length;
          if (count > release.size) throw const FormatException();
          await out.writeFrom(chunk);
          progress?.call(count / release.size);
        }
      } finally {
        await out.close();
      }
      if (!await _matches(partial, release)) throw const FormatException();
      await partial.rename(file.path);
      return file;
    } finally {
      await work.delete(recursive: true);
    }
  }

  /// Never replace the process serving an active share. Windows gets an
  /// isolated portable directory. Launch is explicitly left to the user.
  Future<void> open(UpdateRelease release) async {
    final file = await package(release);
    if (target == UpdateTarget.mac) {
      if ((await Process.run('/usr/bin/open', [file.path])).exitCode != 0) {
        throw const FileSystemException();
      }
      return;
    }
    final root = Platform.environment['SystemRoot']!;
    final dest = await dir.createTemp('DesktopPilot-${release.version}-');
    final exe = File('${dest.path}/DesktopPilot/DesktopPilot.exe');
    final result = await Process.run('$root\\System32\\tar.exe', [
      '-xf',
      file.path,
      '-C',
      dest.path,
    ]);
    if (result.exitCode != 0 || !await exe.exists()) {
      await dest.delete(recursive: true);
      throw const FileSystemException();
    }
    await Process.start('$root\\explorer.exe', [
      '/select,',
      exe.absolute.path,
    ], mode: ProcessStartMode.detached);
  }
}
