import 'dart:async';
import 'dart:isolate';
import 'package:flutter/foundation.dart' show defaultTargetPlatform;
import 'package:flutter/material.dart';
import 'pilot_theme.dart';
import 'package:flutter/services.dart';
import 'local_request.dart';
import 'password_login.dart';

Future<Map<String, dynamic>> saveShareSettings(Map<String, Object?> fields) =>
    Isolate.run(() => nativeRequest('dp_settings', 'save', fields));

class ShareSettings extends StatefulWidget {
  const ShareSettings({
    super.key,
    required this.port,
    this.autoPort = true,
    this.passwordOnly = false,
    required this.fixed,
    this.active = false,
    this.liveCopyIp,
    this.ips = const [],
    this.startup,
    this.save = saveShareSettings,
  });
  final int port;
  final bool autoPort, passwordOnly;
  final bool active;
  final String? liveCopyIp;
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
  late bool autoPort = widget.autoPort;
  late bool enabled = widget.fixed || widget.passwordOnly;
  late bool auto = widget.startup != null;
  late bool control = widget.startup?['control'] == true;
  late bool lockControl = widget.startup?['lockControl'] == true;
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
    if (!widget.passwordOnly && auto && !widget.ips.contains(ip)) {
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
        'autoPort': autoPort,
        if (!widget.passwordOnly && (auto || widget.startup != null))
          'startup': auto
              ? {
                  'ip': ip,
                  'control': control,
                  'relay': relay,
                  if (control && lockControl) 'lockControl': true,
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
        prefixIcon: const Icon(Icons.lock_outline, size: 19),
      ),
    ),
  );
  @override
  Widget build(BuildContext context) => PopScope(
    canPop: !busy,
    child: AlertDialog(
      title: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          PilotTitle(
            Icons.lock_outline,
            widget.passwordOnly ? '普通共享永久密码' : '密码与端口',
          ),
          if (error != null)
            Padding(
              padding: const EdgeInsets.only(top: 8),
              child: Semantics(
                liveRegion: true,
                child: Text(
                  error!,
                  style: pilotNote.copyWith(color: PilotColors.danger),
                ),
              ),
            ),
        ],
      ),
      content: SingleChildScrollView(
        child: SizedBox(
          width: 448,
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              if (!widget.passwordOnly) ...[
                const PilotSection('局域网直连'),
                SegmentedButton<bool>(
                  expandedInsets: EdgeInsets.zero,
                  showSelectedIcon: false,
                  segments: const [
                    ButtonSegment(value: true, label: Text('自动选端口')),
                    ButtonSegment(value: false, label: Text('指定端口')),
                  ],
                  selected: {autoPort},
                  onSelectionChanged: busy || widget.active
                      ? null
                      : (values) => setState(() {
                          autoPort = values.single;
                          if (autoPort) port.text = widget.port.toString();
                          error = null;
                        }),
                ),
                const SizedBox(height: 14),
                TextField(
                  controller: port,
                  style: const TextStyle(color: PilotColors.ink),
                  enabled: !busy && !widget.active && !autoPort,
                  keyboardType: TextInputType.number,
                  inputFormatters: [
                    FilteringTextInputFormatter.digitsOnly,
                    LengthLimitingTextInputFormatter(5),
                  ],
                  decoration: InputDecoration(
                    labelText: autoPort && !widget.active ? '首选端口' : '直连端口',
                    prefixIcon: const Icon(Icons.lan_outlined, size: 19),
                    suffixIcon: autoPort
                        ? null
                        : TextButton(
                            onPressed: busy || widget.active
                                ? null
                                : () => port.text = '$defaultDirectPort',
                            child: const Text('恢复默认'),
                          ),
                  ),
                ),
                const SizedBox(height: 8),
                Text(
                  style: pilotNote,
                  widget.active
                      ? '共享中可修改密码，新密码对后续登录生效。修改端口请先停止共享。'
                      : autoPort
                      ? '端口被占用时自动更换并记住新端口。请复制首页的完整地址。'
                      : '指定端口被占用时会提示。使用默认端口 $defaultDirectPort 时，对方只需输入本机 IP。',
                ),
                const Divider(height: 28),
              ] else
                const Text('用于普通共享直连和 ID 中继，不会更改常驻服务密码。', style: pilotNote),
              if (!widget.passwordOnly || widget.fixed)
                SwitchListTile(
                  contentPadding: EdgeInsets.zero,
                  title: Text(widget.passwordOnly ? '启用永久密码' : '固定密码'),
                  subtitle: const Text('临时密码和固定密码都允许 AI 读取共享窗口的控件。开启控制后也可操作。'),
                  value: enabled,
                  onChanged: busy
                      ? null
                      : (v) => setState(() {
                          enabled = v;
                          if (!v) {
                            auto = false;
                            control = false;
                            copyOut = false;
                            lockControl = false;
                            relay = false;
                          }
                          password.clear();
                          repeat.clear();
                          error = null;
                        }),
                ),
              Text(
                style: pilotNote,
                enabled
                    ? (widget.passwordOnly
                          ? '请使用 12 到 128 个字符，首尾不能有空格。'
                          : '每次开启普通局域网共享后，都能使用固定密码登录。临时密码仍可用。')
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
              ],
              if (enabled && !widget.passwordOnly) ...[
                const Divider(height: 24),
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
                            lockControl = false;
                            relay = false;
                          }
                        }),
                ),
                if (auto) ...[
                  Text(
                    style: pilotNote,
                    defaultTargetPlatform == TargetPlatform.macOS
                        ? '仅在所选 IP 可用时共享主屏幕（含通知，不含声音）。切换用户时暂停，返回原会话后自动恢复。手动停止后本次不再恢复。'
                        : '在所选 IP 可用时共享主屏幕，包括通知，不含声音。解锁、唤醒或显示器变化后会自动恢复。手动停止后本次不再恢复。',
                  ),
                  const SizedBox(height: 16),
                  DropdownButtonFormField<String>(
                    isExpanded: true,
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
                            if (!control) {
                              copyOut = false;
                              lockControl = false;
                            }
                          }),
                  ),
                  if (control && defaultTargetPlatform == TargetPlatform.macOS)
                    CheckboxListTile(
                      contentPadding: EdgeInsets.zero,
                      title: const Text('允许远程操作 Mac 锁屏'),
                      subtitle: const Text(
                        '下次自动共享时，已获控制权的原生客户端可尝试操作系统锁屏。仍需本人输入 Mac 密码。锁屏时暂停剪贴板。',
                      ),
                      value: lockControl,
                      onChanged: busy
                          ? null
                          : (v) => setState(() => lockControl = v == true),
                    ),
                  if (control &&
                      (defaultTargetPlatform == TargetPlatform.macOS ||
                          defaultTargetPlatform == TargetPlatform.windows))
                    CheckboxListTile(
                      contentPadding: EdgeInsets.zero,
                      title: const Text('自动发送新复制的文本到控制端'),
                      subtitle: Text(
                        widget.liveCopyIp != null && ip == widget.liveCopyIp
                            ? '更改此项并保存后立即用于当前共享。文本可能包含密码和验证码。'
                            : '下次共享时生效，当前连接不变。文本可能包含密码和验证码。',
                      ),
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
            ],
          ),
        ),
      ),
      actions: [
        OutlinedButton(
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
    this.service,
    required this.issue,
    this.managed = false,
    this.invitationOnly = false,
    this.servicePin,
    this.serviceStatus,
  });
  final String address;
  final bool fixed, active;
  final Map<String, dynamic>? info;
  final int relay;
  final VoidCallback edit;
  final VoidCallback? service;
  final ValueChanged<bool> issue;
  final bool managed, invitationOnly;
  final String? servicePin, serviceStatus;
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
  static const hint = TextStyle(fontSize: 12, color: PilotColors.muted);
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
        if (widget.managed) ...[
          const Text('局域网地址', style: hint),
          Row(
            children: [
              _value(addr.isEmpty ? '—' : addr),
              if (addr.isNotEmpty)
                _action('复制地址', Icons.copy_outlined, () => _copy(addr)),
            ],
          ),
          const SizedBox(height: 8),
          Text(widget.serviceStatus ?? '正在查询常驻服务', style: hint),
          if (widget.fixed)
            const Text(
              '固定密码已启用',
              style: TextStyle(fontSize: 12, color: PilotColors.green),
            ),
          if (widget.servicePin case final String pin
              when RegExp(r'^[0-9a-f]{64}$').hasMatch(pin)) ...[
            const SizedBox(height: 8),
            const Text('安全码 · 请与对方核对', style: hint),
            SelectableText(
              safetyCode(pin),
              style: const TextStyle(fontWeight: FontWeight.w600),
            ),
          ],
        ] else if (!widget.active || info != null) ...[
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
                  style: TextStyle(fontSize: 11, color: PilotColors.green),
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
        if (!widget.invitationOnly)
          Wrap(
            children: [
              TextButton.icon(
                onPressed: widget.edit,
                icon: const Icon(Icons.settings_outlined, size: 17),
                label: Text(widget.managed ? '服务密码与端口' : '密码与端口'),
              ),
              if (widget.service != null)
                TextButton.icon(
                  onPressed: widget.service,
                  icon: const Icon(Icons.dns_outlined, size: 17),
                  label: const Text('常驻服务'),
                ),
            ],
          ),
        const SizedBox(height: 8),
      ],
    );
  }
}

String shareFailure(Object error, int port) {
  if (error is ArgumentError) return '无法加载共享组件，请完整解压同一版本的安装包。';
  return switch (error is StateError ? error.message : '') {
    'port_in_use' => 'TCP $port 已被占用。请在「密码与端口」更换端口或开启自动选端口。',
    'port_denied' =>
      '系统拒绝监听 TCP $port。该端口可能被 RustDesk 等程序独占或被系统保留。请更换端口或开启自动选端口。',
    'invalid_bind' => '所选局域网地址不可用，请检查网络并重新选择本机地址。',
    'bind_failed' => '无法监听本机网络地址，请检查网卡和「密码与端口」设置。',
    'share_settings' => '无法读写共享设置，请检查用户配置目录的写入权限。',
    'device_identity' =>
      '无法读取设备身份，请检查 .desktop-pilot/host.identity 的权限，或恢复原文件。',
    'shortcut_busy' => 'Ctrl+Alt+F10 正被其他程序使用，请释放该快捷键后重试。',
    'display_changed' || 'dpi_unavailable' => '显示器配置已变化或缩放不可用，请重新选择显示器。',
    'desktop_unavailable' => '当前桌面不可用，请登录并解锁桌面后重试。',
    'protected_window' => '此窗口受系统保护，请选择其他窗口。',
    'window_unresponsive' => '所选窗口没有响应，请等待应用恢复后重试。',
    'unsupported_window_size' => '窗口尺寸不支持，请调整大小后重试。',
    'window_changed' ||
    'window_unavailable' ||
    'invalid_window' ||
    'window_not_listed' => '所选窗口已变化或不可用，请重新选择窗口。',
    'capture_failed' => '无法采集画面，请检查显示器连接或重新选择可见窗口。',
    'audio_unavailable' => '无法采集系统声音，请检查默认播放设备，或取消声音共享后重试。',
    'clipboard_unavailable' => '剪贴板不可用，请取消剪贴板共享后重试。',
    'not_sharing' => '共享已停止，请重新选择共享内容。',
    _ => '无法启动共享，请重新选择显示器或窗口，关闭附加选项后重试。',
  };
}
