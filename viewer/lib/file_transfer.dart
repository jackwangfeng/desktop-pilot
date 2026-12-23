import 'dart:async';
import 'local_request.dart';
import 'transfer_native.dart';
import 'dart:io';
import 'package:flutter/material.dart';
import 'pilot_theme.dart';
import 'package:flutter/services.dart';

Map<String, dynamic> _request(
  String op, [
  Map<String, Object> fields = const {},
]) => nativeRequest('dp_file', op, fields);

class FileTransferButton extends StatelessWidget {
  const FileTransferButton({super.key, this.labeled = false});
  final bool labeled;
  @override
  Widget build(BuildContext context) {
    void open() => showDialog<void>(
      context: context,
      barrierDismissible: false,
      builder: (_) => const _Transfer(),
    );
    const icon = Icon(Icons.drive_folder_upload_outlined, size: 21);
    return labeled
        ? OutlinedButton.icon(
            icon: icon,
            label: const Text('传输文件'),
            onPressed: open,
          )
        : IconButton(icon: icon, tooltip: '传输文件', onPressed: open);
  }
}

String _size(int n) => n < 1024
    ? '$n B'
    : n < 1048576
    ? '${(n / 1024).toStringAsFixed(1)} KiB'
    : '${(n / 1048576).toStringAsFixed(2)} MiB';

class _Transfer extends StatefulWidget {
  const _Transfer();
  @override
  State<_Transfer> createState() => _TransferState();
}

class _TransferState extends State<_Transfer> {
  final invitation = TextEditingController();
  Map<String, dynamic> status = {};
  List<String> ips = [];
  String? ip;
  String? path;
  int? size;
  Timer? timer;
  bool copied = false;
  bool send = true;
  bool priority = true;
  bool ownsJob = false;
  bool folder = false;
  bool selecting = false;
  bool imageCopied = false;
  String? warning;
  Directory? imageTemp;
  File? receivedImage;
  final drop = TransferDrop();
  @override
  void initState() {
    super.initState();
    try {
      ips = List<String>.from(_request('addresses')['ips'] as List);
      ip = ips.firstOrNull;
      drop.listen((selection) {
        if (mounted &&
            send &&
            status.isEmpty &&
            !selecting &&
            ModalRoute.isCurrentOf(context) == true) {
          _select(selection);
        }
      });
    } catch (_) {
      status = {'phase': 'error', 'error': 'unavailable'};
    }
  }

  @override
  void dispose() {
    timer?.cancel();
    if (ownsJob) _request('cancel');
    drop.dispose();
    _cleanImage();
    invitation.dispose();
    super.dispose();
  }

  void _run(String op, [Map<String, Object> args = const {}]) {
    if (op == 'receive' && invitation.text.length > 4096) {
      setState(() => status = {'phase': 'error', 'error': 'invalid'});
      return;
    }
    final result = _request(op, args);
    setState(() => status = result);
    if (result['phase'] == 'error') return;
    ownsJob = true;
    invitation.clear();
    timer ??= Timer.periodic(const Duration(milliseconds: 200), (tick) {
      final current = _request('poll');
      if (['done', 'error'].contains(current['phase'])) tick.cancel();
      setState(() => status = current);
    });
  }

  Future<void> _cleanImage() async {
    final old = imageTemp;
    imageTemp = null;
    if (old == null) return;
    // On Windows an in-flight transfer may briefly retain a file handle.
    for (var i = 0; i < 4; i++) {
      try {
        await old.delete(recursive: true);
        return;
      } on FileSystemException {
        await Future<void>.delayed(const Duration(milliseconds: 500));
      }
    }
  }

  Future<void> _image() async {
    setState(() {
      selecting = true;
      warning = null;
    });
    try {
      final bytes = await readClipboardImage();
      if (!mounted) return;
      await _cleanImage();
      final dir = await Directory.systemTemp.createTemp('pilot-image-');
      imageTemp = dir;
      final file = File(
        '${dir.path}${Platform.pathSeparator}DesktopPilot-${DateTime.now().millisecondsSinceEpoch}.png',
      );
      await file.writeAsBytes(bytes);
      if (!mounted) {
        await _cleanImage();
        return;
      }
      setState(() {
        path = file.path;
        size = bytes.length;
        folder = false;
      });
    } catch (_) {
      if (mounted) setState(() => warning = '请先复制静态图片，最大 1600 万像素、32 MiB。');
    } finally {
      if (!mounted) {
        await _cleanImage();
      } else {
        setState(() => selecting = false);
      }
    }
  }

  Future<void> _copyImage() async {
    setState(() => selecting = true);
    try {
      await writeClipboardImage(
        receivedImage!,
        () => mounted && ModalRoute.isCurrentOf(context) == true,
      );
      if (mounted) setState(() => imageCopied = true);
    } catch (_) {
      if (mounted) setState(() => warning = '无法复制，请检查是否为有效的静态 PNG 图片。');
    } finally {
      if (mounted) setState(() => selecting = false);
    }
  }

  Future<void> _choose(bool directory, {bool sendFolder = false}) async {
    final selection = await showDialog<String>(
      context: context,
      builder: (_) =>
          _LocalPath(folder: directory || sendFolder, sendFolder: sendFolder),
    );
    if (!mounted || selection == null) return;
    if (directory) {
      if (status['phase'] == 'offer') {
        final String name = status['name'];
        if (supportsLocalTransfer &&
            name.toLowerCase().endsWith('.png') &&
            status['size'] <= maxPngBytes) {
          receivedImage = File('$selection${Platform.pathSeparator}$name');
        }
        _run('save', {'dir': selection});
      }
      return;
    }
    await _select(selection);
  }

  Future<void> _select(String selection) async {
    if (selecting) return;
    setState(() {
      selecting = true;
      warning = null;
    });
    try {
      final type = await FileSystemEntity.type(selection, followLinks: false);
      if (type != FileSystemEntityType.file &&
          type != FileSystemEntityType.directory) {
        throw StateError('invalid');
      }
      final length = type == FileSystemEntityType.file
          ? await File(selection).length()
          : null;
      if (!mounted) return;
      await _cleanImage();
      if (mounted) {
        setState(() {
          path = selection;
          size = length;
          folder = length == null;
        });
      }
    } catch (_) {
      if (mounted) setState(() => warning = '无法读取此项目。请选择普通文件或文件夹。');
    } finally {
      if (mounted) setState(() => selecting = false);
    }
  }

  List<Widget> _content() {
    final phase = status['phase'];
    if (phase == 'error') {
      return [
        Text(switch (status['error']) {
          'exists' => '目标文件已存在，未覆盖。请选择其他目录并重新邀请。',
          'expired' => '邀请、接收确认或重连已超时，请重新邀请。',
          'invalid' => '请选择普通文件，或检查文件名、地址和邀请链接。',
          'folder' => '文件夹含链接、不支持的名称或超出 ZIP 限制。',
          'size' => '单个文件不能超过 8 GiB。',
          'tls' => '无法验证发送方证书。',
          'digest' || 'changed' => '文件变化或校验失败，已取消。',
          'publish' => '无法保存。请选择支持硬链接的本地磁盘。',
          'unavailable' => '请更新 DesktopPilot 后重试。',
          _ => '传输未完成或未收到确认，请核对文件和网络后重新邀请。',
        }),
      ];
    }
    if (phase == 'done') {
      return [
        Text(send ? '对方已接收并核对文件。' : '文件已通过 SHA-256 校验并保存。'),
        if (receivedImage != null)
          OutlinedButton.icon(
            onPressed: selecting ? null : _copyImage,
            icon: const Icon(Icons.copy),
            label: Text(imageCopied ? '图片已复制' : '将接收的图片复制到剪贴板'),
          ),
      ];
    }
    if (phase == 'offer') {
      return [
        Text('来自 ${status["ip"]} · ${_size(status["size"])}'),
        SelectableText(
          status['name'],
          style: const TextStyle(fontSize: 18, fontWeight: FontWeight.bold),
        ),
        const Text('请核对发送人和文件名。90 秒内选择接收目录。不会覆盖同名文件或自动打开。'),
        FilledButton.icon(
          onPressed: () => _choose(true),
          icon: const Icon(Icons.folder_open),
          label: const Text('选择目录并接收'),
        ),
      ];
    }
    if (phase == 'waiting') {
      return [
        Text('${status["name"]} · ${_size(status["size"])}'),
        const Text('仅将链接发给可信设备。持有者可以下载该文件一次，邀请 5 分钟内有效。请保持窗口打开。'),
        FilledButton.icon(
          onPressed: () async {
            await Clipboard.setData(ClipboardData(text: status['invite']));
            if (mounted) setState(() => copied = true);
          },
          icon: const Icon(Icons.copy),
          label: Text(copied ? '文件邀请已复制' : '复制文件邀请'),
        ),
      ];
    }
    if (phase == 'stream' || phase == 'retry') {
      final int done = status['done'], total = status['size'];
      return [
        if (phase == 'retry') const Text('连接中断，正在等待原设备恢复连接…'),
        LinearProgressIndicator(value: total == 0 ? 1 : done / total),
        Text('${_size(done)} / ${_size(total)}'),
      ];
    }
    if (phase != null) {
      return [
        const LinearProgressIndicator(),
        Text(
          phase == 'packing'
              ? '正在打包文件夹…'
              : phase == 'approval'
              ? '等待接收方确认…'
              : '正在连接…',
        ),
      ];
    }
    return [
      SegmentedButton<bool>(
        segments: const [
          ButtonSegment(value: true, label: Text('发送文件')),
          ButtonSegment(value: false, label: Text('接收文件')),
        ],
        selected: {send},
        onSelectionChanged: (v) => setState(() => send = v.single),
      ),
      if (send) ...[
        if (ips.isEmpty)
          const Text('没有可用的局域网地址。')
        else
          DropdownButton<String>(
            isExpanded: true,
            value: ip,
            items: [
              for (final address in ips)
                DropdownMenuItem(value: address, child: Text('局域网 · $address')),
            ],
            onChanged: (v) => setState(() => ip = v),
          ),
        if (supportsLocalTransfer)
          const Text('拖入一个文件或文件夹，或选择下方来源。', style: pilotNote),
        Wrap(
          spacing: 8,
          runSpacing: 8,
          children: [
            OutlinedButton(
              onPressed: selecting ? null : () => _choose(false),
              child: const Text('文件'),
            ),
            OutlinedButton(
              onPressed: selecting
                  ? null
                  : () => _choose(false, sendFolder: true),
              child: const Text('文件夹'),
            ),
            if (supportsLocalTransfer)
              OutlinedButton(
                onPressed: selecting ? null : _image,
                child: const Text('剪贴板图片'),
              ),
          ],
        ),
        if (selecting) const LinearProgressIndicator(),
        if (path != null)
          Text(
            folder
                ? '$path → ZIP'
                : imageTemp != null
                ? '剪贴板图片 · ${_size(size!)}'
                : '$path · ${_size(size!)}',
          ),
        Text(
          folder
              ? '将发送整个文件夹的可见内容，忽略点文件，不跟随链接。ZIP 最大 2 GiB、1 万项。'
              : imageTemp != null
              ? '发送当前图片的 PNG 快照。复制邀请会替换本机剪贴板。'
              : '单个文件最大 8 GiB。',
          style: pilotNote,
        ),
        CheckboxListTile(
          contentPadding: EdgeInsets.zero,
          title: const Text('优先远控，发送限速 8 MiB/s'),
          value: priority,
          onChanged: (v) => setState(() => priority = v ?? true),
        ),
        FilledButton(
          onPressed: selecting || path == null || ip == null
              ? null
              : () => _run('send', {
                  'path': path!,
                  'ip': ip!,
                  'priority': priority,
                  'folder': folder,
                }),
          child: const Text('创建一次性文件邀请'),
        ),
      ] else ...[
        TextField(
          controller: invitation,
          obscureText: true,
          autocorrect: false,
          enableSuggestions: false,
          decoration: const InputDecoration(labelText: '粘贴文件邀请链接'),
        ),
        const Text('先查看文件名和大小，确认后再保存。'),
        FilledButton(
          onPressed: () => _run('receive', {'invite': invitation.text.trim()}),
          child: const Text('查看待接收文件'),
        ),
      ],
    ];
  }

  @override
  Widget build(BuildContext context) => AlertDialog(
    title: const PilotTitle(Icons.folder_outlined, '文件传输'),
    scrollable: true,
    content: SizedBox(
      width: 420,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        mainAxisSize: MainAxisSize.min,
        children: [
          if (warning != null)
            Text(warning!, style: const TextStyle(color: PilotColors.danger)),
          for (final item in _content())
            Padding(padding: const EdgeInsets.only(bottom: 12), child: item),
        ],
      ),
    ),
    actions: [
      TextButton(
        onPressed: () => Navigator.pop(context),
        child: Text(
          ownsJob && !['done', 'error'].contains(status['phase'])
              ? '取消传输'
              : '关闭',
        ),
      ),
    ],
  );
}

class _LocalPath extends StatefulWidget {
  const _LocalPath({required this.folder, required this.sendFolder});
  final bool sendFolder;
  final bool folder;
  @override
  State<_LocalPath> createState() => _LocalPathState();
}

class _LocalPathState extends State<_LocalPath> {
  late final field = TextEditingController(
    text:
        Platform.environment[Platform.isWindows ? 'USERPROFILE' : 'HOME'] ??
        Directory.current.path,
  );
  late Directory dir;
  late Future<List<FileSystemEntity>> entries;
  @override
  void initState() {
    super.initState();
    _open(field.text);
  }

  @override
  void dispose() {
    field.dispose();
    super.dispose();
  }

  void _open(String path) {
    dir = Directory(path).absolute;
    field.text = dir.path;
    entries = dir
        .list(followLinks: false)
        .where((e) => e is Directory || (!widget.folder && e is File))
        .toList()
        .then(
          (list) => list
            ..sort(
              (a, b) => (a is Directory) == (b is Directory)
                  ? a.path.compareTo(b.path)
                  : a is Directory
                  ? -1
                  : 1,
            ),
        );
  }

  @override
  Widget build(BuildContext context) => AlertDialog(
    title: Text(
      widget.sendFolder
          ? '选择发送文件夹'
          : widget.folder
          ? '选择保存目录'
          : '选择发送文件',
    ),
    content: SizedBox(
      width: 490,
      height: 360,
      child: Column(
        children: [
          Row(
            children: [
              IconButton(
                onPressed: () => setState(() => _open(dir.parent.path)),
                icon: const Icon(Icons.arrow_upward),
                tooltip: '上级目录',
              ),
              Expanded(
                child: TextField(
                  controller: field,
                  onSubmitted: (p) => setState(() => _open(p)),
                ),
              ),
              IconButton(
                onPressed: () => setState(() => _open(field.text)),
                icon: const Icon(Icons.arrow_forward),
                tooltip: '打开目录',
              ),
            ],
          ),
          Expanded(
            child: FutureBuilder<List<FileSystemEntity>>(
              future: entries,
              builder: (context, snapshot) {
                if (snapshot.connectionState != ConnectionState.done) {
                  return const Center(child: CircularProgressIndicator());
                }
                if (snapshot.hasError) {
                  return const Center(child: Text('无法读取目录'));
                }
                final files = snapshot.requireData;
                return ListView.builder(
                  itemCount: files.length,
                  itemBuilder: (context, i) {
                    final entry = files[i];
                    return ListTile(
                      leading: Icon(
                        entry is Directory
                            ? Icons.folder_outlined
                            : Icons.description_outlined,
                      ),
                      title: Text(
                        entry.path.split(Platform.pathSeparator).last,
                        overflow: TextOverflow.ellipsis,
                      ),
                      onTap: () => entry is Directory
                          ? setState(() => _open(entry.path))
                          : Navigator.pop(context, entry.path),
                    );
                  },
                );
              },
            ),
          ),
        ],
      ),
    ),
    actions: [
      TextButton(
        onPressed: () => Navigator.pop(context),
        child: const Text('取消'),
      ),
      if (widget.folder)
        FilledButton(
          onPressed: () {
            if (field.text != dir.path) {
              setState(() => _open(field.text));
              return;
            }
            Navigator.pop(context, dir.path);
          },
          child: Text(widget.sendFolder ? '选择此文件夹' : '接收到此目录'),
        ),
    ],
  );
}
