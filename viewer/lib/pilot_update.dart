import 'dart:ffi';
import 'dart:io';

import 'package:flutter/material.dart';

import 'pilot_about.dart' show pilotBuild, pilotVersion;
import 'pilot_theme.dart';
import 'update_release.dart';

final supportsPilotUpdate =
    Abi.current() == Abi.windowsX64 || Abi.current() == Abi.macosArm64;
final _store = UpdateStore(
  Directory(
    '${Platform.environment[Platform.isWindows ? 'LOCALAPPDATA' : 'HOME']}/.desktop-pilot/updates',
  ),
  Platform.isWindows ? UpdateTarget.windows : UpdateTarget.mac,
);
bool _checking = false;

Future<void> checkPilotUpdate(
  BuildContext context, {
  bool automatic = false,
}) async {
  if (!supportsPilotUpdate) return;
  if (_checking) {
    if (!automatic) {
      ScaffoldMessenger.of(
        context,
      ).showSnackBar(const SnackBar(content: Text('正在后台检查或下载更新，请稍后重试。')));
    }
    return;
  }
  final home =
      Platform.environment[Platform.isWindows ? 'LOCALAPPDATA' : 'HOME'];
  if (home == null || !File(home).isAbsolute) {
    if (!automatic) {
      ScaffoldMessenger.of(
        context,
      ).showSnackBar(const SnackBar(content: Text('未找到更新目录。')));
    }
    return;
  }
  _checking = true;
  try {
    _store.load();
    if (!automatic) {
      await showDialog<void>(
        context: context,
        builder: (_) => const _UpdateDialog(),
      );
      return;
    }
    if (!_store.due) return;
    final release = await _store.check(pilotVersion, int.parse(pilotBuild));
    if (release == null || !context.mounted || !_store.automatic) return;
    final download = _store.download;
    if (download) await _store.package(release);
    if (!context.mounted || ModalRoute.isCurrentOf(context) == false) return;
    ScaffoldMessenger.of(context).showSnackBar(
      SnackBar(
        duration: const Duration(seconds: 10),
        content: Text(
          'DesktopPilot ${release.version} ${download ? '已下载并校验' : '可更新'}',
        ),
        action: SnackBarAction(
          label: '查看',
          onPressed: () {
            if (context.mounted) checkPilotUpdate(context);
          },
        ),
      ),
    );
  } catch (_) {
    // Launch checks should never interrupt a desktop session.
    if (!automatic && context.mounted) {
      ScaffoldMessenger.of(
        context,
      ).showSnackBar(const SnackBar(content: Text('无法打开更新设置，请检查目录权限。')));
    }
  } finally {
    _checking = false;
  }
}

class _UpdateDialog extends StatefulWidget {
  const _UpdateDialog();
  @override
  State<_UpdateDialog> createState() => _UpdateDialogState();
}

class _UpdateDialogState extends State<_UpdateDialog> {
  UpdateRelease? _available;
  bool _busy = false, _done = false;
  String _message = '';
  double? _progress;

  @override
  void initState() {
    super.initState();
    _run();
  }

  Future<void> _run() async {
    if (_busy) return;
    final release = _available;
    setState(() {
      _busy = true;
      _message = release == null ? '正在检查更新…' : '正在下载并校验安装包…';
    });
    try {
      if (release == null) {
        _available = await _store.check(pilotVersion, int.parse(pilotBuild));
        _message = _available == null
            ? '当前已是最新版本。'
            : '发现新版本 ${_available!.version}  ·  ${(_available!.size / 1048576).toStringAsFixed(1)} MB';
      } else {
        await _store.package(
          release,
          progress: (value) {
            if (mounted && (_progress == null || value - _progress! >= 0.01)) {
              setState(() => _progress = value);
            }
          },
        );
        if (!mounted) return;
        setState(
          () => _message = Platform.isWindows ? '正在解压到独立目录…' : '正在打开安装包…',
        );
        await _store.open(release);
        _message = Platform.isWindows
            ? '已解压到独立目录。先从托盘退出旧版，再双击目录中的 DesktopPilot.exe。'
            : '已打开安装包。请从 Dock 退出旧版，再将 DesktopPilot 拖入「应用程序」。';
        _done = true;
      }
    } on FormatException {
      _message = '版本、签名或文件校验失败，已阻止更新。';
      _available = null;
    } on FileSystemException {
      _message = '无法写入或打开更新，请检查磁盘空间和目录权限。';
    } catch (_) {
      _message = '更新服务暂时不可用，请稍后重试。';
    } finally {
      if (mounted) {
        setState(() {
          _busy = false;
          _progress = null;
        });
      }
    }
  }

  void _configure({bool? automatic, bool? download}) {
    setState(() {
      try {
        _store.configure(automatic: automatic, download: download);
      } catch (_) {
        _message = '更新设置未保存，请检查目录写入权限。';
      }
    });
  }

  @override
  Widget build(BuildContext context) => PopScope(
    canPop: !_busy || _available == null,
    child: AlertDialog(
      title: const PilotTitle(Icons.system_update_alt, '软件更新'),
      scrollable: true,
      content: SizedBox(
        width: 380,
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            const Text(
              '当前版本  $pilotVersion  ·  构建 $pilotBuild',
              style: pilotNote,
            ),
            const SizedBox(height: 12),
            Text(_message),
            if (_busy) ...[
              const SizedBox(height: 12),
              LinearProgressIndicator(value: _progress),
            ],
            if (_available != null) ...[
              const SizedBox(height: 8),
              const Text('不会自动替换正在运行的程序。退出旧版会中断共享。', style: pilotNote),
            ],
            const Divider(height: 24),
            SwitchListTile(
              title: const Text('启动时检查更新'),
              subtitle: const Text('每天最多自动检查一次。'),
              value: _store.automatic,
              onChanged: (value) => _configure(automatic: value),
            ),
            SwitchListTile(
              title: const Text('自动下载更新'),
              subtitle: const Text('仅下载并校验，安装前仍需确认。'),
              value: _store.download,
              onChanged: !_store.automatic
                  ? null
                  : (value) => _configure(download: value),
            ),
          ],
        ),
      ),
      actions: [
        OutlinedButton(
          onPressed: _busy && _available != null
              ? null
              : () => Navigator.pop(context),
          child: const Text('关闭'),
        ),
        if (!_done)
          FilledButton(
            onPressed: _busy ? null : _run,
            child: Text(
              _available == null
                  ? '检查更新'
                  : Platform.isWindows
                  ? '下载并定位新版程序'
                  : '下载并打开安装包',
            ),
          ),
      ],
    ),
  );
}
