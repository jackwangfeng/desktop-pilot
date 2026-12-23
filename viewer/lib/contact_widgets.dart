import 'dart:async';

import 'package:flutter/material.dart';

import 'contacts.dart';
import 'password_login.dart';
import 'pilot_theme.dart';

class ContactEditor extends StatefulWidget {
  const ContactEditor({super.key, required this.book, this.host});
  final ContactBook book;
  final String? host;
  @override
  State<ContactEditor> createState() => _ContactEditorState();
}

class _ContactEditorState extends State<ContactEditor> {
  late final _existing = widget.book[widget.host ?? ''] ?? const Contact();
  final _target = TextEditingController();
  late final _alias = TextEditingController(text: _existing.alias);
  late final _group = TextEditingController(text: _existing.group);
  late bool _favorite = _existing.favorite;
  String? _error;

  @override
  void dispose() {
    _target.dispose();
    _alias.dispose();
    _group.dispose();
    super.dispose();
  }

  void _save() {
    final target = widget.host ?? loginTarget(_target.text.trim());
    final contact = Contact(
      alias: _alias.text.trim(),
      group: _group.text.trim(),
      favorite: _favorite,
    );
    if (target == null || !contactTarget(target)) {
      setState(() => _error = '请输入局域网 IP、IP:端口或 9 位设备 ID。');
    } else if (widget.host == null && widget.book[target] != null) {
      setState(() => _error = '设备已在通讯录中，请直接编辑。');
    } else if (!contact.valid) {
      setState(() => _error = '名称和分组各限 40 个字符，请勿填写链接或密码。');
    } else if (widget.book[target] == null &&
        widget.book.hosts.length >= ContactBook.limit) {
      setState(() => _error = '通讯录已满，请先移除不用的设备。');
    } else if (!widget.book.save(target, contact)) {
      setState(() => _error = '无法保存通讯录，请检查目录写入权限。');
    } else {
      Navigator.pop(context, true);
    }
  }

  @override
  Widget build(BuildContext context) => AlertDialog(
    scrollable: true,
    title: PilotTitle(
      Icons.devices_outlined,
      widget.host == null ? '添加设备' : '编辑设备',
    ),
    content: SizedBox(
      width: 372,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        mainAxisSize: MainAxisSize.min,
        children: [
          if (widget.host == null) ...[
            TextField(
              controller: _target,
              autofocus: true,
              decoration: const InputDecoration(
                labelText: '设备 ID 或局域网地址',
                hintText: '192.168.0.10:21118',
              ),
            ),
            const SizedBox(height: 6),
            const Text('省略端口时使用 21118。请勿输入密码或邀请链接。', style: pilotNote),
          ] else
            Text(widget.host!, style: pilotNote),
          const SizedBox(height: 18),
          TextField(
            controller: _alias,
            autofocus: widget.host != null,
            decoration: const InputDecoration(
              labelText: '设备别名',
              hintText: '例如 办公室电脑',
            ),
          ),
          const SizedBox(height: 16),
          TextField(
            controller: _group,
            onSubmitted: (_) => _save(),
            decoration: InputDecoration(
              labelText: '分组',
              hintText: '输入新分组或留空',
              suffixIcon: widget.book.groups.isEmpty
                  ? null
                  : PopupMenuButton<String>(
                      tooltip: '选择已有分组',
                      icon: const Icon(Icons.arrow_drop_down),
                      onSelected: (value) => _group.text = value,
                      itemBuilder: (_) => [
                        for (final group in widget.book.groups)
                          PopupMenuItem(value: group, child: Text(group)),
                      ],
                    ),
            ),
          ),
          CheckboxListTile(
            title: const Text('收藏设备'),
            value: _favorite,
            onChanged: (v) => setState(() => _favorite = v!),
          ),
          if (_error != null)
            Text(_error!, style: pilotNote.copyWith(color: PilotColors.danger)),
        ],
      ),
    ),
    actions: [
      OutlinedButton(
        onPressed: () => Navigator.pop(context),
        child: const Text('取消'),
      ),
      FilledButton(onPressed: _save, child: const Text('保存')),
    ],
  );
}

class ContactStatus extends StatefulWidget {
  const ContactStatus({
    super.key,
    required this.host,
    this.check = contactAvailable,
  });
  final String host;
  final Future<bool> Function(String) check;
  @override
  State<ContactStatus> createState() => _ContactStatusState();
}

class _ContactStatusState extends State<ContactStatus> {
  bool _busy = false;
  bool? _available;
  Timer? _expire;

  @override
  void dispose() {
    _expire?.cancel();
    super.dispose();
  }

  Future<void> _refresh() async {
    if (_busy) return;
    _expire?.cancel();
    setState(() => _busy = true);
    final result = await widget.check(widget.host);
    if (!mounted) return;
    setState(() {
      _busy = false;
      _available = result;
    });
    _expire = Timer(const Duration(seconds: 30), () {
      if (mounted) setState(() => _available = null);
    });
  }

  @override
  Widget build(BuildContext context) {
    if (isDeviceId(widget.host)) {
      return const Text('中继 · 状态未知', style: pilotNote);
    }
    if (!contactTarget(widget.host)) {
      return const Text('请确认端口', style: pilotNote);
    }
    return TextButton.icon(
      style: TextButton.styleFrom(
        padding: const EdgeInsets.symmetric(horizontal: 4),
        minimumSize: const Size(0, 34),
        tapTargetSize: MaterialTapTargetSize.shrinkWrap,
        foregroundColor: _available == true
            ? PilotColors.green
            : PilotColors.blue,
        textStyle: const TextStyle(fontSize: 12),
      ),
      onPressed: _busy ? null : _refresh,
      icon: Icon(
        _available == true && !_busy
            ? Icons.check_circle_outline
            : Icons.refresh,
        size: 15,
      ),
      label: Text(
        _busy
            ? '检查中…'
            : switch (_available) {
                true => '可达 · 未验证',
                false => '未响应 · 重试',
                null => '检查状态',
              },
        maxLines: 1,
        overflow: TextOverflow.ellipsis,
      ),
    );
  }
}
