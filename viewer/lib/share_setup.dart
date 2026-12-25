import 'package:flutter/foundation.dart' show defaultTargetPlatform;
import 'package:flutter/material.dart';
import 'password_login.dart';
import 'pilot_theme.dart';

enum ShareScope {
  window('单个窗口'),
  windows('所有可见窗口'),
  desktop('整个桌面');

  const ShareScope(this.label);
  final String label;
}

typedef ShareSelection = ({
  ShareScope scope,
  String? ip,
  int xid,
  int monitor,
  bool write,
  bool ai,
  bool audio,
  bool clipboard,
  bool copyOut,
  bool relay,
  bool fixed,
});

class ShareSetupDialog extends StatefulWidget {
  const ShareSetupDialog({
    super.key,
    required this.monitors,
    required this.choices,
    required this.ips,
    required this.monitor,
    required this.scope,
    required this.ip,
    required this.xid,
    required this.preferences,
    required this.editSettings,
    required this.stopHint,
    this.invitationOnly = false,
    this.startWithRelay = false,
  });
  final List<String> monitors;
  final List choices;
  final Set<String> ips;
  final int monitor, xid;
  final ShareScope scope;
  final String? ip;
  final Map<String, dynamic> Function() preferences;
  final Future<void> Function() editSettings;
  final String stopHint;
  final bool invitationOnly, startWithRelay;
  @override
  State<ShareSetupDialog> createState() => _ShareSetupDialogState();
}

class _ShareSetupDialogState extends State<ShareSetupDialog> {
  late int monitor = widget.monitor, xid = widget.xid;
  late ShareScope scope = widget.scope;
  late String? ip = widget.ip;
  bool write = false, ai = false, audio = false, clipboard = false;
  late bool relay = widget.startWithRelay;
  late bool fixed =
      widget.startWithRelay && widget.preferences()['fixed'] == true;
  bool? _copyOverride;
  bool get copyOut {
    if (!write || scope != ShareScope.desktop || ip == null) return false;
    if (_copyOverride != null) return _copyOverride!;
    if (widget.invitationOnly) return false;
    final startup = widget.preferences()['startup'];
    return monitor == widget.monitor &&
        startup is Map &&
        startup['ip'] == ip &&
        startup['control'] == true &&
        startup['copyOut'] == true;
  }

  @override
  Widget build(BuildContext context) {
    final monitors = widget.monitors,
        choices = widget.choices,
        ips = widget.ips;
    final preferences = widget.preferences();
    final entire = scope == ShareScope.desktop;
    return AlertDialog(
      title: const PilotTitle(Icons.screen_share_outlined, '共享本机'),
      content: SingleChildScrollView(
        child: SizedBox(
          width: 448,
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              const PilotSection('共享范围'),
              SegmentedButton<ShareScope>(
                showSelectedIcon: false,
                expandedInsets: EdgeInsets.zero,
                segments: [
                  ButtonSegment(
                    value: ShareScope.window,
                    label: const Text('窗口'),
                    icon: const Icon(Icons.web_asset),
                    enabled: choices.isNotEmpty,
                  ),
                  ButtonSegment(
                    value: ShareScope.desktop,
                    enabled: monitors.isNotEmpty,
                    label: const Text('桌面'),
                    icon: const Icon(Icons.desktop_windows_outlined),
                  ),
                ],
                selected: {entire ? ShareScope.desktop : ShareScope.window},
                onSelectionChanged: (v) => setState(() {
                  scope = v.single;
                  ip = scope == ShareScope.desktop
                      ? ip ?? ips.firstOrNull
                      : null;
                  write = false;
                  ai = false;
                  audio = false;
                  clipboard = false;
                  _copyOverride = null;
                }),
              ),
              const SizedBox(height: 16),
              if (entire) ...[
                DropdownButtonFormField<int>(
                  key: const ValueKey('display'),
                  decoration: const InputDecoration(labelText: '显示器'),
                  isExpanded: true,
                  initialValue: monitor,
                  items: [
                    for (var i = 0; i < monitors.length; i++)
                      DropdownMenuItem(
                        value: i,
                        child: Text(
                          monitors[i],
                          overflow: TextOverflow.ellipsis,
                        ),
                      ),
                  ],
                  onChanged: (v) => setState(() {
                    monitor = v!;
                    write = false;
                    audio = false;
                    clipboard = false;
                    _copyOverride = null;
                  }),
                ),
                const SizedBox(height: 8),
                const Text(
                  style: pilotNote,
                  '共享所选显示器的全部内容，包括通知和新打开的窗口。键盘跟随系统焦点，可能作用于其他屏幕。',
                ),
                const SizedBox(height: 8),
                Text(
                  widget.stopHint,
                  style: pilotNote.copyWith(color: PilotColors.blue),
                ),
              ] else
                DropdownButtonFormField<int>(
                  key: const ValueKey('window'),
                  decoration: const InputDecoration(labelText: '应用窗口'),
                  isExpanded: true,
                  initialValue: xid,
                  items: [
                    for (final w in choices)
                      DropdownMenuItem<int>(
                        value: w['xid'],
                        child: Text(
                          "${w['title']}  #${w['xid']}",
                          overflow: TextOverflow.ellipsis,
                        ),
                      ),
                  ],
                  onChanged: (v) => setState(() {
                    xid = v!;
                    scope = ShareScope.window;
                    ai = false;
                    write = false;
                  }),
                ),
              const Divider(height: 26),
              const PilotSection('连接方式'),
              DropdownButtonFormField<String>(
                decoration: const InputDecoration(
                  prefixIcon: Icon(Icons.lan_outlined, size: 19),
                ),
                isExpanded: true,
                initialValue: ip ?? '',
                items: [
                  for (final host in ips)
                    DropdownMenuItem(value: host, child: Text('局域网直连 · $host')),
                  const DropdownMenuItem(value: '', child: Text('仅本机 / 手动转发')),
                ],
                onChanged: (v) => setState(() {
                  ip = v == '' ? null : v;
                  if (ip == null) {
                    relay = false;
                    fixed = false;
                  }
                  if (!entire) {
                    scope = ShareScope.window;
                  }
                  write = false;
                  ai = false;
                  audio = false;
                  clipboard = false;
                  _copyOverride = null;
                }),
              ),
              if (widget.invitationOnly && ip != null && !ai)
                SwitchListTile(
                  contentPadding: EdgeInsets.zero,
                  title: const Text('允许 ID 中继'),
                  subtitle: const Text('用本机 ID 和一次性密码连接所选内容。结束邀请后下线。'),
                  value: relay,
                  onChanged: (v) => setState(() => relay = v),
                ),
              if (widget.invitationOnly && ip != null && !ai) ...[
                if (preferences['fixed'] == true)
                  CheckboxListTile(
                    contentPadding: EdgeInsets.zero,
                    title: const Text('允许普通共享永久密码登录'),
                    subtitle: const Text('适用于本次直连和中继。一次性密码仍可用。'),
                    value: fixed,
                    onChanged: (v) => setState(() => fixed = v == true),
                  ),
                TextButton.icon(
                  icon: const Icon(Icons.lock_outline),
                  label: const Text('设置普通共享永久密码'),
                  onPressed: () async {
                    final hadPassword = preferences['fixed'] == true;
                    await widget.editSettings();
                    if (mounted) {
                      setState(
                        () => fixed =
                            widget.preferences()['fixed'] == true &&
                            (!hadPassword || fixed),
                      );
                    }
                  },
                ),
                const Text('单独分配邀请端口。结束邀请不会中断常驻服务。', style: pilotNote),
              ] else if (ip != null && !ai)
                TextButton.icon(
                  onPressed: () async {
                    await widget.editSettings();
                    if (context.mounted) setState(() {});
                  },
                  icon: const Icon(Icons.settings_outlined),
                  label: Text(
                    "端口 ${preferences['port'] ?? defaultDirectPort} · ${preferences['autoPort'] == true ? '自动' : '指定'} · ${preferences['fixed'] == true ? '固定密码和临时密码' : '临时密码'} · 修改",
                  ),
                ),
              if (defaultTargetPlatform == TargetPlatform.windows &&
                  ip != null &&
                  !ai)
                const Text(
                  style: pilotNote,
                  'Windows 无需单独授权录屏。若无法直连，请检查专用网络防火墙是否允许 DesktopPilot。',
                ),
              if (ips.isEmpty) const Text('未找到可用的局域网 IPv4 地址'),
              const Divider(height: 26),
              const PilotSection("共享权限"),
              if (ip != null && !ai)
                const Text(
                  '使用密码登录的 AI 可读取共享范围内的窗口和控件。允许控制后，AI 也能填表和点击按钮。',
                  style: pilotNote,
                ),
              if (entire && ip == null)
                const Text('本机连接仅支持查看桌面。选择局域网地址后可授权控制。')
              else if (!entire && ip != null) ...[
                CheckboxListTile(
                  title: const Text('创建 AI 专用邀请'),
                  subtitle: const Text('分享此窗口的画面、控件名称、类型、状态和位置。有效期 15 分钟。'),
                  value: ai,
                  onChanged: (v) => setState(() {
                    ai = v!;
                    if (ai) {
                      relay = false;
                      fixed = false;
                    }
                    scope = ShareScope.window;
                    write = false;
                  }),
                ),
                if (ai) ...[
                  CheckboxListTile(
                    title: const Text('扩展到桌面可见窗口（含新窗口）'),
                    subtitle: const Text('AI 可跨应用读取窗口标题、画面与控件。请先关闭私人窗口。'),
                    value: scope == ShareScope.windows,
                    onChanged: (v) => setState(() {
                      scope = v! ? ShareScope.windows : ShareScope.window;
                      write = false;
                    }),
                  ),
                ] else
                  const Text('普通邀请仅共享所选窗口的画面。'),
                CheckboxListTile(
                  title: Text(ai ? '允许 AI 填写文本和点击控件' : '允许密码登录的 AI 操作此窗口'),
                  subtitle: const Text('操作可能提交表单或修改文件。默认只读。'),
                  value: write,
                  onChanged: (v) => setState(() => write = v!),
                ),
              ] else ...[
                if (!entire)
                  CheckboxListTile(
                    value: scope == ShareScope.windows,
                    onChanged: (v) => setState(
                      () => scope = v! ? ShareScope.windows : ShareScope.window,
                    ),
                    title: const Text('共享所有可见窗口（含新窗口）'),
                  ),
                if (entire && ip != null)
                  CheckboxListTile(
                    value: audio,
                    onChanged: (v) => setState(() => audio = v!),
                    title: const Text('共享系统声音'),
                    subtitle: const Text('包括默认输出设备上的通话和通知，不采集麦克风'),
                  ),
                CheckboxListTile(
                  value: write,
                  onChanged: (v) => setState(() {
                    write = v!;
                    if (!write) {
                      clipboard = false;
                      _copyOverride = null;
                    }
                  }),
                  title: Text(entire ? '允许远程控制整个桌面' : '允许操作'),
                  subtitle: Text(
                    entire ? '对方可以使用鼠标和键盘操作本机应用' : '允许切换焦点、修改文字和点击控件',
                  ),
                ),
                if (entire && ip != null && write)
                  CheckboxListTile(
                    value: copyOut,
                    onChanged: (v) => setState(() => _copyOverride = v!),
                    title: const Text('自动发送新复制的文本到控制端'),
                    subtitle: const Text(
                      '仅发送新复制的纯文本，可能包含邀请链接、密码或验证码。不会授予手动读写权限。',
                    ),
                  ),
                if (entire && ip != null && write)
                  CheckboxListTile(
                    value: clipboard,
                    onChanged: (v) => setState(() => clipboard = v!),
                    title: const Text('允许读写文本剪贴板'),
                    subtitle: const Text('对方可手动获取或覆盖剪贴板文本，包括邀请链接、密码和验证码'),
                  ),
              ],
            ],
          ),
        ),
      ),
      actions: [
        OutlinedButton(
          onPressed: () => Navigator.pop(context),
          child: const Text('取消'),
        ),
        FilledButton(
          onPressed: () => Navigator.pop<ShareSelection>(context, (
            scope: scope,
            ip: ip,
            xid: xid,
            monitor: monitor,
            write: write,
            ai: ai,
            audio: audio,
            clipboard: clipboard,
            copyOut: copyOut,
            fixed:
                widget.invitationOnly &&
                fixed &&
                !ai &&
                ip != null &&
                preferences['fixed'] == true,
            relay: widget.invitationOnly && relay && !ai && ip != null,
          )),
          child: Text(
            ai
                ? (write ? '创建 AI 操作邀请' : '创建 AI 只读邀请')
                : widget.invitationOnly && relay && ip != null
                ? (write ? '开启 ID 共享并允许控制' : '开启 ID 只读共享')
                : ip != null
                ? (write ? '局域网共享并允许控制' : '局域网只读共享')
                : (write ? '开始共享' : '只读共享'),
          ),
        ),
      ],
    );
  }
}
