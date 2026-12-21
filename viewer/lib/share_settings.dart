import 'dart:async';
import 'dart:isolate';
import 'dart:io' show Platform;
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'local_request.dart';
import 'password_login.dart';

Future<Map<String, dynamic>> saveShareSettings(Map<String, Object?> fields) =>
    Isolate.run(() => nativeRequest('dp_settings', 'save', fields));

class ShareSettings extends StatefulWidget {
  const ShareSettings({
    super.key,
    required this.port,
    required this.fixed,
    this.active = false,
    this.ips = const [],
    this.startup,
    this.save = saveShareSettings,
  });
  final int port;
  final bool active;
  final List<String> ips;
  final Map<String, dynamic>? startup;
  final bool fixed;
  final Future<Map<String, dynamic>> Function(Map<String, Object?>) save;
  @override
  State<ShareSettings> createState() => _ShareSettingsState();
}

class _ShareSettingsState extends State<ShareSettings> {
  late final port = TextEditingController(text: widget.port.toString());
  final password = TextEditingController();
  final repeat = TextEditingController();
  late bool enabled = widget.fixed;
  late bool auto = widget.startup != null;
  late bool control = widget.startup?['control'] == true;
  late bool copyOut = widget.startup?['copyOut'] == true;
  late bool relay = widget.startup?['relay'] == true;
  late String? ip = widget.startup?['ip'] ?? widget.ips.firstOrNull;
  bool busy = false;
  String? error;
  @override
  void dispose() {
    port.dispose();
    password.dispose();
    repeat.dispose();
    super.dispose();
  }

  Future<void> _save() async {
    if (busy) return;
    final number = int.tryParse(port.text);
    final secret = password.text;
    final change =
        enabled &&
        (!widget.fixed || secret.isNotEmpty || repeat.text.isNotEmpty);
    if (number == null || number < 1024 || number > 65535) {
      setState(() => error = '请输入 1024 到 65535 之间的端口号。');
      return;
    }
    if (change &&
        (secret.runes.length < 12 ||
            secret.runes.length > 128 ||
            secret.trim() != secret ||
            RegExp(r'[\x00-\x1f\x7f]').hasMatch(secret))) {
      setState(() => error = '固定密码需 12 到 128 个字符，首尾不能有空格。');
      return;
    }
    if (change && secret != repeat.text) {
      setState(() => error = '两次输入的密码不一致。');
      return;
    }
    if (auto && !widget.ips.contains(ip)) {
      setState(() => error = '请选择可用的局域网地址，或关闭自动共享。');
      return;
    }
    setState(() {
      busy = true;
      error = null;
    });
    try {
      final result = await widget.save({
        'port': number,
        if (auto || widget.startup != null)
          'startup': auto
              ? {
                  'ip': ip,
                  'control': control,
                  'relay': relay,
                  if (control && copyOut) 'copyOut': true,
                }
              : null,
        if (!enabled) 'password': null,
        if (change) 'password': secret,
      });
      if (result['port'] != number || result['fixed'] != enabled) {
        throw StateError('save');
      }
      if (mounted) Navigator.pop(context, result);
    } catch (_) {
      if (mounted) {
        setState(() {
          busy = false;
          error = '保存失败，请检查设置和目录写入权限。';
        });
      }
    }
  }

  Widget _field(TextEditingController ctrl, String label) => Padding(
    padding: const EdgeInsets.only(top: 12),
    child: TextField(
      controller: ctrl,
      enabled: !busy,
      obscureText: true,
      autocorrect: false,
      enableSuggestions: false,
      enableIMEPersonalizedLearning: false,
      decoration: InputDecoration(
        labelText: label,
        border: const OutlineInputBorder(),
      ),
    ),
  );
  @override
  Widget build(BuildContext context) => PopScope(
    canPop: !busy,
    child: AlertDialog(
      title: const Text('密码与端口'),
      scrollable: true,
      content: SizedBox(
        width: 400,
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            const SizedBox(height: 6),
            TextField(
              controller: port,
              enabled: !busy && !widget.active,
              keyboardType: TextInputType.number,
              inputFormatters: [
                FilteringTextInputFormatter.digitsOnly,
                LengthLimitingTextInputFormatter(5),
              ],
              decoration: InputDecoration(
                labelText: '直连端口',
                border: const OutlineInputBorder(),
                suffixIcon: TextButton(
                  onPressed: busy || widget.active
                      ? null
                      : () => port.text = '$defaultDirectPort',
                  child: const Text('恢复默认'),
                ),
              ),
            ),
            const SizedBox(height: 8),
            Text(
              widget.active
                  ? '共享中可修改密码，新密码对后续登录生效。修改端口请先停止共享。'
                  : '使用默认端口 $defaultDirectPort 时，对方只需输入本机 IP。',
            ),
            const Divider(height: 28),
            SwitchListTile(
              contentPadding: EdgeInsets.zero,
              title: const Text('固定密码'),
              value: enabled,
              onChanged: busy
                  ? null
                  : (v) => setState(() {
                      enabled = v;
                      if (!v) {
                        auto = false;
                        control = false;
                        copyOut = false;
                        relay = false;
                      }
                      password.clear();
                      repeat.clear();
                      error = null;
                    }),
            ),
            Text(
              enabled
                  ? '每次开启普通局域网共享后，都能使用固定密码登录。临时密码仍可用。'
                  : widget.fixed
                  ? '保存后将删除固定密码并关闭启动时自动共享。'
                  : '仅在主动共享时接受临时密码或邀请链接。',
            ),
            if (enabled) ...[
              _field(
                password,
                widget.fixed ? '新密码（留空保留原密码）' : '设置密码（至少 12 个字符）',
              ),
              _field(repeat, '确认密码'),
              SwitchListTile(
                contentPadding: EdgeInsets.zero,
                title: const Text('启动 DesktopPilot 时自动共享主显示器'),
                value: auto,
                onChanged: busy
                    ? null
                    : (v) => setState(() {
                        auto = v;
                        if (!v) {
                          control = false;
                          copyOut = false;
                          relay = false;
                        }
                      }),
              ),
              if (auto) ...[
                const Text(
                  '每次打开应用都会共享当时的主屏幕，包括通知。仅在所选 IP 可用时启动，不共享声音。停止本次共享不会取消此设置。',
                ),
                DropdownButtonFormField<String>(
                  initialValue: widget.ips.contains(ip) ? ip : null,
                  decoration: const InputDecoration(labelText: '局域网地址'),
                  hint: const Text('请选择可用地址'),
                  items: [
                    for (final addr in widget.ips)
                      DropdownMenuItem(value: addr, child: Text(addr)),
                  ],
                  onChanged: busy ? null : (v) => setState(() => ip = v),
                ),
                CheckboxListTile(
                  contentPadding: EdgeInsets.zero,
                  title: const Text('自动允许远程控制'),
                  subtitle: const Text('登录者可以操作键鼠、访问文件和运行程序。'),
                  value: control,
                  onChanged: busy
                      ? null
                      : (v) => setState(() {
                          control = v == true;
                          if (!control) copyOut = false;
                        }),
                ),
                if (control && Platform.isMacOS)
                  CheckboxListTile(
                    contentPadding: EdgeInsets.zero,
                    title: const Text('自动发送新复制的文本到控制端'),
                    subtitle: const Text('控制端可接收 Mac 新复制的纯文本，可能包含密码和验证码。'),
                    value: copyOut,
                    onChanged: busy
                        ? null
                        : (v) => setState(() => copyOut = v == true),
                  ),
                CheckboxListTile(
                  contentPadding: EdgeInsets.zero,
                  title: const Text('自动开启 ID 中继'),
                  subtitle: const Text('允许通过设备 ID 从其他网络连接。'),
                  value: relay,
                  onChanged: busy
                      ? null
                      : (v) => setState(() => relay = v == true),
                ),
              ],
            ],
            if (error != null)
              Padding(
                padding: const EdgeInsets.only(top: 12),
                child: Text(
                  error!,
                  style: TextStyle(color: Theme.of(context).colorScheme.error),
                ),
              ),
          ],
        ),
      ),
      actions: [
        TextButton(
          onPressed: busy ? null : () => Navigator.pop(context),
          child: const Text('取消'),
        ),
        FilledButton(
          onPressed: busy ? null : _save,
          child: Text(busy ? '保存中…' : '保存'),
        ),
      ],
    ),
  );
}

class HostAccess extends StatefulWidget {
  const HostAccess({
    super.key,
    required this.address,
    required this.fixed,
    required this.active,
    required this.info,
    required this.relay,
    required this.edit,
    required this.issue,
  });
  final String address;
  final bool fixed, active;
  final Map<String, dynamic>? info;
  final int relay;
  final VoidCallback edit;
  final ValueChanged<bool> issue;
  @override
  State<HostAccess> createState() => _HostAccessState();
}

class _HostAccessState extends State<HostAccess> {
  bool reveal = false;
  Timer? timer;
  @override
  void didUpdateWidget(HostAccess oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.info?['password'] != widget.info?['password']) {
      timer?.cancel();
      reveal = false;
    }
  }

  @override
  void dispose() {
    timer?.cancel();
    super.dispose();
  }

  void _toggle() {
    timer?.cancel();
    setState(() => reveal = !reveal);
    if (reveal) {
      timer = Timer(const Duration(seconds: 15), () {
        if (mounted) setState(() => reveal = false);
      });
    }
  }

  Future<void> _copy(String value) async {
    try {
      await Clipboard.setData(ClipboardData(text: value));
    } on PlatformException {
      return;
    }
    if (mounted) {
      ScaffoldMessenger.of(context).showSnackBar(
        const SnackBar(content: Text('已复制'), duration: Duration(seconds: 1)),
      );
    }
  }

  Widget _action(String title, IconData icon, VoidCallback call) => IconButton(
    tooltip: title,
    onPressed: call,
    icon: Icon(icon, size: 17),
    constraints: const BoxConstraints.tightFor(width: 32, height: 34),
    padding: EdgeInsets.zero,
    visualDensity: VisualDensity.standard,
  );
  static const hint = TextStyle(fontSize: 12, color: Color(0xff586b86));
  static const strong = TextStyle(fontSize: 16, fontWeight: FontWeight.w600);
  Widget _value(String value) => Expanded(
    child: FittedBox(
      fit: BoxFit.scaleDown,
      alignment: Alignment.centerLeft,
      child: Text(value, style: strong),
    ),
  );
  @override
  Widget build(BuildContext context) {
    final info = widget.info;
    final password = info?['password'] as String?;
    final addr = info?['address'] as String? ?? widget.address;
    final relay = widget.relay > 0;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (!widget.active || info != null) ...[
          const Text('局域网地址', style: hint),
          Row(
            children: [
              _value(addr.isEmpty ? '暂无可用网卡' : addr),
              if (addr.isNotEmpty)
                _action('复制地址', Icons.copy_outlined, () => _copy(addr)),
            ],
          ),
          const SizedBox(height: 6),
          Row(
            children: [
              const Expanded(child: Text('临时密码', style: hint)),
              if (widget.fixed)
                const Text(
                  '固定密码已启用',
                  style: TextStyle(fontSize: 11, color: Color(0xff098469)),
                ),
            ],
          ),
          if (info != null) ...[
            Row(
              children: [
                if (password != null) ...[
                  _value(reveal ? groupCode(password, 4) : '•••• •••• ••••'),
                  _action(
                    reveal ? '隐藏临时密码' : '显示临时密码',
                    reveal
                        ? Icons.visibility_off_outlined
                        : Icons.visibility_outlined,
                    _toggle,
                  ),
                  _action('复制临时密码', Icons.copy_outlined, () => _copy(password)),
                ] else
                  const Expanded(child: Text('已使用或过期', style: hint)),
                _action(
                  '重新生成临时密码',
                  Icons.refresh_rounded,
                  () => widget.issue(relay),
                ),
              ],
            ),
            if (password != null)
              Text(
                '单次有效 · 剩余 ${((info['remaining'] as int) / 60).ceil()} 分钟',
                style: hint,
              ),
            const SizedBox(height: 8),
            if (info['viewers'] != null)
              Text("正在查看  ${info['viewers']} / 4 台 · 首台优先控制", style: hint),
            const Text('安全码 · 请与对方核对', style: hint),
            FittedBox(
              fit: BoxFit.scaleDown,
              alignment: Alignment.centerLeft,
              child: Text(
                safetyCode(info['fingerprint']),
                style: const TextStyle(
                  fontSize: 14,
                  fontWeight: FontWeight.w600,
                ),
              ),
            ),
            Row(
              children: [
                Expanded(
                  child: Text(switch (widget.relay) {
                    1 => 'ID 中继连接中…',
                    2 => 'ID 中继已上线',
                    3 => 'ID 中继已配对',
                    _ => '允许 ID 中继',
                  }, style: const TextStyle(fontSize: 13)),
                ),
                Switch(value: relay, onChanged: widget.issue),
              ],
            ),
          ] else ...[
            const SizedBox(height: 5),
            const Text('开启局域网共享后自动生成', style: TextStyle(fontSize: 13)),
          ],
        ] else
          const Text('当前共享仅支持邀请连接', style: hint),
        Align(
          alignment: Alignment.centerLeft,
          child: TextButton.icon(
            onPressed: widget.edit,
            icon: const Icon(Icons.settings_outlined, size: 17),
            label: const Text('密码与端口'),
          ),
        ),
        const SizedBox(height: 8),
      ],
    );
  }
}
