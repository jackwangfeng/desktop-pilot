import 'dart:convert';
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'pilot_theme.dart';
import 'password_login.dart';

enum BrokerAction { status, install, stop, start, resume, quit, edit, remove }

enum BrokerState { absent, running, stopped, pending }

typedef BrokerResult = ({
  String? desktop,
  bool system,
  BrokerState state,
  String? endpoint,
  String? pin,
});
typedef BrokerCommand =
    Future<BrokerResult> Function(
      BrokerAction action,
      String? address,
      int port,
      bool control,
      bool system,
    );

Future<BrokerResult> runBroker(
  BrokerAction action,
  String? address,
  int port,
  bool control,
  bool system, {
  bool rotate = false,
}) async {
  final root = Platform.environment['SystemRoot'];
  final script = File(
    '${File(Platform.resolvedExecutable).parent.path}\\service\\service-manager.ps1',
  );
  if (root == null || !await script.exists()) throw StateError('21');
  final shell = '$root\\System32\\WindowsPowerShell\\v1.0\\powershell.exe';
  final result = await Process.run(
    shell,
    [
      '-NoProfile',
      '-NonInteractive',
      '-ExecutionPolicy',
      'RemoteSigned',
      '-File',
      script.path,
      '-Mode',
      action.name,
      if (action == BrokerAction.edit) ...[
        '-Port',
        '$port',
        if (rotate) '-Rotate',
      ],
      if (action == BrokerAction.install) ...[
        '-Address',
        address!,
        '-Port',
        '$port',
        if (control) '-AllowControl',
        if (system) '-SystemDesktop',
      ],
    ],
    stdoutEncoding: null,
    stderrEncoding: null,
  );
  if (result.exitCode != 0) throw StateError('${result.exitCode}');
  if (action != BrokerAction.status) {
    return runBroker(BrokerAction.status, null, 0, false, false);
  }
  final data = jsonDecode(utf8.decode(result.stdout as List<int>)) as Map;
  return (
    desktop: data['desktop'] as String?,
    system: data['system'] == true,
    state: BrokerState.values.byName(data['state'] as String),
    endpoint: data['endpoint'] as String?,
    pin: data['pin'] as String?,
  );
}

Future<bool> confirmBrokerStop(BuildContext context) async =>
    await showDialog<bool>(
      context: context,
      builder: (ctx) => AlertDialog(
        title: const Text('停用常驻服务？'),
        content: const Text('将断开远程连接并关闭服务自动启动，直到手动启动服务。请先确认有其他方式访问这台电脑。'),
        actions: [
          TextButton(
            autofocus: true,
            onPressed: () => Navigator.pop(ctx, false),
            child: const Text('取消'),
          ),
          FilledButton(
            onPressed: () => Navigator.pop(ctx, true),
            child: const Text('确认'),
          ),
        ],
      ),
    ) ==
    true;

/// Quit stops this run only. Stop in the settings panel also disables startup.
Future<bool> quitBroker({BrokerCommand command = runBroker}) async {
  final result = await command(BrokerAction.quit, null, 0, false, false);
  return result.state == BrokerState.stopped ||
      result.state == BrokerState.absent;
}

Future<BrokerResult?> disableBroker(
  BuildContext context, {
  BrokerCommand command = runBroker,
}) async {
  if (!await confirmBrokerStop(context) || !context.mounted) return null;
  final result = await command(BrokerAction.stop, null, 0, false, false);
  if (result.state != BrokerState.stopped &&
      result.state != BrokerState.absent) {
    throw StateError('stop_unconfirmed');
  }
  return result;
}

class WindowsServiceDialog extends StatefulWidget {
  const WindowsServiceDialog({
    super.key,
    required this.ips,
    this.command = runBroker,
  });
  final List<String> ips;
  final BrokerCommand command;

  @override
  State<WindowsServiceDialog> createState() => _WindowsServiceDialogState();
}

class _WindowsServiceDialogState extends State<WindowsServiceDialog> {
  final port = TextEditingController(text: '21118');
  late String? ip = widget.ips.firstOrNull;
  bool control = false;
  bool system = false;
  BrokerResult? status;
  BrokerAction? pending;
  String? error;

  @override
  void initState() {
    super.initState();
    _run(BrokerAction.status);
  }

  @override
  void dispose() {
    port.dispose();
    super.dispose();
  }

  Future<void> _run(BrokerAction action) async {
    if (pending != null) return;
    final number = int.tryParse(port.text) ?? 0;
    if (action == BrokerAction.install &&
        (ip == null || number < 1024 || number > 65535)) {
      setState(() => error = '请选择本机地址并输入 1024 到 65535 之间的端口号。');
      return;
    }
    final resume = action == BrokerAction.resume;
    if (action == BrokerAction.stop &&
        (!await confirmBrokerStop(context) || !mounted)) {
      return;
    }
    if (resume || action == BrokerAction.remove) {
      final approved = await showDialog<bool>(
        context: context,
        builder: (ctx) => AlertDialog(
          title: Text(resume ? '恢复桌面共享？' : '卸载常驻服务？'),
          content: Text(
            resume
                ? '将按原有查看或控制权限共享主屏。等待中的连接可能立即恢复。'
                : '将断开服务连接并删除独立密码和证书。请先确认有其他方式访问这台电脑。',
          ),
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(ctx),
              child: const Text('取消'),
            ),
            FilledButton(
              onPressed: () => Navigator.pop(ctx, true),
              child: const Text('确认'),
            ),
          ],
        ),
      );
      if (!mounted || approved != true) return;
    }
    if (action == BrokerAction.install && system) {
      final approved = await showDialog<bool>(
        context: context,
        builder: (ctx) => AlertDialog(
          title: const Text('启用系统模式？'),
          content: Text(
            '这台电脑上所有账号的登录、锁屏、管理员授权和安全软件提示都会共享。'
            '${control ? '拿到密码的人可以直接操作这些界面。' : '拿到密码的人可以看到这些界面。'}'
            '请只在可信的局域网使用，并设置较长的独立密码。',
          ),
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(ctx),
              child: const Text('取消'),
            ),
            FilledButton(
              onPressed: () => Navigator.pop(ctx, true),
              child: const Text('启用并安装'),
            ),
          ],
        ),
      );
      if (!mounted || approved != true) return;
    }
    setState(() {
      pending = action;
      error = null;
    });
    try {
      final result = await widget.command(action, ip, number, control, system);
      if (mounted) setState(() => status = result);
    } catch (e) {
      if (!mounted) return;
      setState(() {
        error = switch (e is StateError ? e.message : '') {
          '21' => '缺少服务组件，请完整解压 Windows 安装包。',
          '22' => '请选择有效的局域网 IPv4 地址。',
          '23' => '端口已占用，请换一个端口，保留现有共享。',
          '24' => '已取消管理员授权。',
          '25' => '请使用当前 Windows 账号授权。切换管理员账号会改变共享对象。',
          '27' => '登录任务未就绪或与当前账号不匹配，请刷新状态。',
          '28' => '未观察到桌面进程，请检查登录任务和快捷键冲突。',
          '26' => '密码长度不符或两次输入不一致，请重新安装。',
          _ => '操作未确认。请刷新状态，检查管理员权限和 PowerShell 脚本策略。',
        };
        if (action == BrokerAction.status) status = null;
      });
    } finally {
      if (mounted) setState(() => pending = null);
    }
  }

  @override
  Widget build(BuildContext context) {
    final state = status?.state;
    final busy = pending != null;
    final install = state == BrokerState.absent;
    final running = state == BrokerState.running;
    return PopScope(
      canPop: !busy,
      child: AlertDialog(
        title: const PilotTitle(Icons.dns_outlined, 'Windows 常驻服务'),
        content: SizedBox(
          width: 422,
          child: SingleChildScrollView(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              mainAxisSize: MainAxisSize.min,
              children: [
                Row(
                  children: [
                    Expanded(
                      child: Text(switch (state) {
                        BrokerState.absent => '未安装 · 安装后由服务负责共享',
                        BrokerState.running =>
                          status?.endpoint ?? '服务运行中 · 尚未确认监听地址',
                        BrokerState.stopped => '服务已停止',
                        BrokerState.pending => '服务状态变化中，请稍后刷新',
                        null => busy ? '正在查询服务…' : '状态未知',
                      }, style: const TextStyle(fontWeight: FontWeight.w600)),
                    ),
                    IconButton(
                      tooltip: '刷新状态',
                      onPressed: busy ? null : () => _run(BrokerAction.status),
                      icon: const Icon(Icons.refresh),
                    ),
                  ],
                ),
                if (install) ...[
                  const Text(
                    '开机启动服务，当前账号登录后自动共享主屏。请选用空闲端口，安装不会修改防火墙。',
                    style: pilotNote,
                  ),
                  const SizedBox(height: 16),
                  DropdownButtonFormField<String>(
                    initialValue: ip,
                    decoration: const InputDecoration(labelText: '本机局域网地址'),
                    items: [
                      for (final addr in widget.ips)
                        DropdownMenuItem(value: addr, child: Text(addr)),
                    ],
                    onChanged: busy
                        ? null
                        : (value) => setState(() => ip = value),
                  ),
                  if (ip == null)
                    const Text('未找到局域网地址，联网后请重新打开。', style: pilotNote),
                  const SizedBox(height: 12),
                  TextField(
                    controller: port,
                    enabled: !busy,
                    keyboardType: TextInputType.number,
                    inputFormatters: [
                      FilteringTextInputFormatter.digitsOnly,
                      LengthLimitingTextInputFormatter(5),
                    ],
                    decoration: const InputDecoration(labelText: '服务端口'),
                  ),
                  SwitchListTile(
                    contentPadding: EdgeInsets.zero,
                    title: const Text('允许远程控制'),
                    subtitle: Text(
                      control ? '持有密码的人和 AI 都能操作桌面' : '仅允许查看',
                      style: pilotNote,
                    ),
                    value: control,
                    onChanged: busy ? null : (v) => setState(() => control = v),
                  ),
                  SwitchListTile(
                    contentPadding: EdgeInsets.zero,
                    title: const Text('系统模式'),
                    subtitle: Text(
                      system
                          ? '包括登录、锁屏、管理员授权和安全软件提示，不提供 AI 接口'
                          : '仅共享当前账号登录并解锁后的桌面',
                      style: pilotNote,
                    ),
                    value: system,
                    onChanged: busy ? null : (v) => setState(() => system = v),
                  ),
                  const Text(
                    '确认 Windows 管理员授权后，在弹出的窗口中输入两次独立密码（12 到 128 个字符）。',
                    style: pilotNote,
                  ),
                ] else if (running) ...[
                  Text(switch (status?.desktop) {
                    'running' => '桌面进程运行中，画面可用性以实际连接为准。',
                    'starting' => '正在等待桌面进程启动，请稍后刷新。',
                    'missing' => '未发现桌面进程。已配置登录任务时可手动恢复。',
                    _ => '无法确认桌面进程，请使用安装时的账号检查。',
                  }, style: pilotNote),
                  if (status?.desktop == 'missing' && status?.endpoint != null)
                    OutlinedButton(
                      onPressed: busy ? null : () => _run(BrokerAction.resume),
                      child: const Text('恢复桌面共享'),
                    ),
                  if (status?.pin case final String pin when pin.length == 64)
                    Padding(
                      padding: const EdgeInsets.only(bottom: 10),
                      child: SelectableText('服务安全码  ${safetyCode(pin)}'),
                    ),
                  Text(
                    status?.system == true
                        ? '系统模式已启用，登录、锁屏和受保护的提示也会共享。连接期间屏幕顶部有提示，Ctrl+Alt+F11 可停止共享。关闭窗口保留共享，托盘退出会停止服务。'
                        : '监听成功后，桌面仍需用户登录并解锁。Ctrl+Alt+F11 可结束本次桌面共享。关闭窗口保留共享，托盘退出会停止服务。',
                    style: pilotNote,
                  ),
                ] else if (state == BrokerState.stopped)
                  const Text('启动后将恢复原有授权和已配置的登录任务。', style: pilotNote),
                if (busy) ...[
                  const SizedBox(height: 12),
                  const LinearProgressIndicator(),
                  if (pending == BrokerAction.install)
                    const Text('等待 Windows 授权及密码设置…', style: pilotNote),
                ],
                if (error != null)
                  Padding(
                    padding: const EdgeInsets.only(top: 10),
                    child: Text(
                      error!,
                      style: pilotNote.copyWith(color: PilotColors.danger),
                    ),
                  ),
              ],
            ),
          ),
        ),
        actions: [
          if (running || state == BrokerState.stopped)
            TextButton(
              onPressed: busy ? null : () => _run(BrokerAction.remove),
              child: const Text('卸载服务'),
            ),
          TextButton(
            onPressed: busy ? null : () => Navigator.pop(context),
            child: const Text('关闭'),
          ),
          if (install || running || state == BrokerState.stopped)
            FilledButton(
              onPressed: busy || (install && ip == null)
                  ? null
                  : () => _run(
                      install
                          ? BrokerAction.install
                          : running
                          ? BrokerAction.stop
                          : BrokerAction.start,
                    ),
              child: Text(
                install
                    ? '安装常驻服务'
                    : running
                    ? '停用服务'
                    : '启动服务',
              ),
            ),
        ],
      ),
    );
  }
}

class BrokerSettings extends StatefulWidget {
  const BrokerSettings({super.key, required this.port, this.save = editBroker});
  final int? port;
  final Future<BrokerResult> Function(int, bool) save;
  @override
  State<BrokerSettings> createState() => _BrokerSettingsState();
}

Future<BrokerResult> editBroker(int port, bool rotate) =>
    runBroker(BrokerAction.edit, null, port, false, false, rotate: rotate);

class _BrokerSettingsState extends State<BrokerSettings> {
  late final port = TextEditingController(text: widget.port?.toString() ?? '');
  bool rotate = false, busy = false;
  String? error;
  @override
  void dispose() {
    port.dispose();
    super.dispose();
  }

  Future<void> submit() async {
    final number = int.tryParse(port.text) ?? 0;
    if (number < 1024 || number > 65535) {
      setState(() => error = '端口范围为 1024 到 65535。');
      return;
    }
    if (!rotate && number == widget.port) {
      Navigator.pop(context);
      return;
    }
    setState(() {
      busy = true;
      error = null;
    });
    try {
      final result = await widget.save(number, rotate);
      if (mounted) Navigator.pop(context, result);
    } catch (e) {
      if (mounted) {
        setState(() {
          busy = false;
          error = switch (e is StateError ? e.message : '') {
            '23' => '端口已占用，原共享设置未更改。',
            '24' => '已取消管理员授权。',
            '25' => '请用安装服务的账号授权。',
            '26' => '密码不符合要求或两次输入不一致。',
            '30' => '新设置未生效，已恢复原配置。',
            _ => '未确认更改结果，请刷新服务状态。',
          };
        });
      }
    }
  }

  @override
  Widget build(BuildContext context) => PopScope(
    canPop: !busy,
    child: AlertDialog(
      title: const Text('密码与端口'),
      content: SizedBox(
        width: 400,
        child: SingleChildScrollView(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              TextField(
                controller: port,
                enabled: !busy,
                keyboardType: TextInputType.number,
                inputFormatters: [FilteringTextInputFormatter.digitsOnly],
                decoration: const InputDecoration(labelText: '常驻服务端口'),
              ),
              SwitchListTile(
                contentPadding: EdgeInsets.zero,
                title: const Text('更换永久密码'),
                value: rotate,
                onChanged: busy ? null : (v) => setState(() => rotate = v),
              ),
              if (rotate)
                const Text(
                  '管理员授权后，在弹出窗口中输入两次新密码（12 到 128 个字符）。',
                  style: pilotNote,
                ),
              const Text(
                '保存将短暂断开现有共享连接。更换端口后请用新地址连接，防火墙规则不会自动修改。',
                style: pilotNote,
              ),
              if (error != null)
                Text(error!, style: const TextStyle(color: PilotColors.danger)),
            ],
          ),
        ),
      ),
      actions: [
        TextButton(
          onPressed: busy ? null : () => Navigator.pop(context),
          child: const Text('取消'),
        ),
        FilledButton(
          onPressed: busy ? null : submit,
          child: Text(busy ? '正在保存…' : '保存'),
        ),
      ],
    ),
  );
}
