import 'dart:async';
import 'dart:io';

import 'package:flutter/material.dart';
import 'pilot_theme.dart';
import 'package:flutter/services.dart';

import 'client_native.dart';
import 'password_login.dart';

class LoginDialog extends StatefulWidget {
  const LoginDialog(
    this.target, {
    super.key,
    this.previous,
    this.store,
    this.onRejected,
    this.probe = probeFingerprint,
    this.login = passwordLogin,
  });
  final PasswordSession? previous;
  final CredentialStore? store;
  final VoidCallback? onRejected;
  final Future<String> Function(String) probe;
  final LoginRequest login;
  final String target;
  @override
  State<LoginDialog> createState() => _LoginDialogState();
}

class _LoginDialogState extends State<LoginDialog> {
  final password = TextEditingController();
  String? pin, error;
  bool busy = false, reveal = false, remember = true;
  String? previousPin;
  SavedLogin? saved;
  String? storeWarning;
  bool get changed => previousPin != null && previousPin != pin;
  bool showNetworkSettings = false;

  void _failure(Object e) {
    showNetworkSettings =
        Platform.isMacOS &&
        !isDeviceId(widget.target) &&
        e is SocketException &&
        const {1, 13, 51, 65}.contains(e.osError?.errorCode);
    error = showNetworkSettings
        ? '无法访问局域网。请在「系统设置 → 隐私与安全性 → 本地网络」允许 DesktopPilot，确认双方在同一网络后重试。'
        : connectionError(e);
  }

  Future<void> _networkSettings() async {
    try {
      await Process.run('/usr/bin/open', [
        'x-apple.systempreferences:com.apple.preference.security?Privacy_LocalNetwork',
      ]);
    } on ProcessException {
      // The dialog also shows the navigation path for manual access.
    }
  }

  @override
  void initState() {
    super.initState();
    final previous = widget.previous;
    if (previous != null && previous.matches(widget.target)) {
      previousPin = previous.pin;
      remember = previous.remembered;
      if (remember) saved = previous;
    }
    _probe(initial: true);
  }

  @override
  void dispose() {
    password.dispose();
    super.dispose();
  }

  Future<void> _probe({bool initial = false}) async {
    setState(() {
      busy = true;
      pin = null;
      error = null;
      reveal = false;
    });
    try {
      if (initial && widget.previous == null && widget.store != null) {
        try {
          saved = await widget.store!.read(widget.target);
          previousPin = saved?.pin;
        } catch (_) {
          storeWarning = '无法读取系统凭据，请手动输入密码。';
        }
        if (!mounted) return;
      }
      final value = await widget.probe(widget.target);
      if (mounted) setState(() => pin = value);
    } catch (e) {
      if (mounted) setState(() => _failure(e));
    } finally {
      if (mounted) setState(() => busy = false);
    }
    if (mounted && initial && pin != null && saved != null && !changed) {
      await _login();
    }
  }

  Future<void> _login() async {
    if (busy || pin == null) return;
    setState(() {
      busy = true;
      error = null;
    });
    try {
      final current = saved;
      final result = current != null
          ? await current.renew(widget.target, pin!, widget.login)
          : PasswordSession(
              await widget.login(widget.target, pin!, password.text),
              remember ? password.text : null,
            );
      if (mounted) Navigator.pop(context, result);
    } catch (e) {
      if (!mounted) return;
      if (e is StateError && e.message == 'tls_mismatch') {
        // Never replay on a new certificate. A fresh probe requires another click.
        previousPin = pin;
        await _probe();
        return;
      }
      if (saved != null && e is StateError && e.message == 'bad_password') {
        widget.onRejected?.call();
        try {
          await widget.store?.remove(widget.target);
        } catch (_) {
          storeWarning = '无法清除失效的系统凭据，请删除设备记录后重试。';
        }
        if (!mounted) return;
      }
      setState(() {
        if (e is StateError && e.message == 'bad_password') {
          saved = null;
          password.clear();
        }
        _failure(e);
        busy = false;
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    final relay = isDeviceId(widget.target);
    return PopScope(
      canPop: !busy || pin == null,
      child: AlertDialog(
        scrollable: true,
        title: PilotTitle(
          Icons.devices_outlined,
          relay ? '通过设备 ID 连接' : '局域网直连',
        ),
        content: SizedBox(
          width: 390,
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(
                relay ? groupCode(widget.target, 3) : widget.target,
                style: const TextStyle(
                  fontSize: 21,
                  fontWeight: FontWeight.w600,
                ),
              ),
              const SizedBox(height: 16),
              if (busy) const LinearProgressIndicator(),
              if (storeWarning != null) Text(storeWarning!, style: pilotNote),
              if (pin != null) ...[
                if (changed) ...[
                  const Text(
                    '设备指纹已变化',
                    style: TextStyle(
                      color: PilotColors.danger,
                      fontWeight: FontWeight.w600,
                    ),
                  ),
                  const SizedBox(height: 6),
                  const Text('可能是重新开启了共享，也可能连到了其他设备。请与对方核对新安全码，不一致请取消。'),
                  const SizedBox(height: 10),
                  Text('原安全码  ${safetyCode(previousPin!)}', style: pilotNote),
                  const SizedBox(height: 4),
                  const Text('新安全码', style: pilotNote),
                ] else if (previousPin == null)
                  const Text('请与共享方核对安全码，不一致时请取消。')
                else
                  const Text('安全码与上次一致。'),
                const SizedBox(height: 8),
                SelectableText(
                  safetyCode(pin!),
                  style: const TextStyle(
                    color: PilotColors.blue,
                    fontSize: 19,
                    letterSpacing: 1.2,
                  ),
                ),
                const SizedBox(height: 14),
                if (saved != null) ...[
                  const Text('确认后将使用上次的密码重新登录。'),
                  TextButton(
                    onPressed: busy ? null : () => setState(() => saved = null),
                    child: const Text('改用其他密码'),
                  ),
                ] else ...[
                  TextField(
                    controller: password,
                    autocorrect: false,
                    enableSuggestions: false,
                    obscureText: !reveal,
                    enabled: !busy,
                    onSubmitted: changed ? null : (_) => _login(),
                    enableIMEPersonalizedLearning: false,
                    decoration: InputDecoration(
                      labelText: '临时密码或固定密码',
                      border: const OutlineInputBorder(),
                      suffixIcon: IconButton(
                        tooltip: reveal ? '隐藏密码' : '显示密码',
                        onPressed: () => setState(() => reveal = !reveal),
                        icon: Icon(
                          reveal
                              ? Icons.visibility_off_outlined
                              : Icons.visibility_outlined,
                        ),
                      ),
                    ),
                  ),
                  CheckboxListTile(
                    controlAffinity: ListTileControlAffinity.leading,
                    value: remember,
                    title: Text(widget.store == null ? '本次运行记住密码' : '记住密码'),
                    subtitle: Text(
                      widget.store == null
                          ? '仅保存在内存中，退出应用或删除记录后清除。'
                          : '由系统凭据库保存，删除设备记录时一并清除。',
                    ),
                    onChanged: busy
                        ? null
                        : (value) => setState(() => remember = value == true),
                  ),
                ],
              ],
              if (error != null)
                Padding(
                  padding: const EdgeInsets.only(top: 14),
                  child: Text(
                    error!,
                    style: TextStyle(
                      color: Theme.of(context).colorScheme.error,
                    ),
                  ),
                ),
            ],
          ),
        ),
        actions: [
          if (error != null && showNetworkSettings)
            TextButton(
              onPressed: _networkSettings,
              child: const Text('打开本地网络设置'),
            ),
          TextButton(
            onPressed: busy && pin != null
                ? null
                : () => Navigator.pop(context),
            child: const Text('取消'),
          ),
          if (pin == null)
            FilledButton(
              onPressed: busy ? null : _probe,
              child: Text(busy ? '正在连接…' : '重试'),
            )
          else
            FilledButton(
              onPressed: busy ? null : _login,
              child: Text(
                changed
                    ? '确认新安全码并登录'
                    : previousPin == null
                    ? '确认安全码并登录'
                    : '登录',
              ),
            ),
        ],
      ),
    );
  }
}

class AccessDialog extends StatefulWidget {
  const AccessDialog({
    super.key,
    required this.id,
    this.initial,
    required this.issue,
    required this.status,
  });
  final String id;
  final Map<String, dynamic>? initial;
  final Map<String, dynamic> Function(int) issue;
  final int Function() status;
  @override
  State<AccessDialog> createState() => _AccessDialogState();
}

class _AccessDialogState extends State<AccessDialog> {
  late int status = widget.status();
  late bool relay = status > 0;
  late final Timer timer;
  Map<String, dynamic>? issued;
  bool reveal = false;
  String? error;
  DateTime? expires;
  @override
  void initState() {
    super.initState();
    issued = widget.initial;
    if (issued != null) {
      expires = DateTime.now().add(
        Duration(seconds: issued!['remaining'] ?? 600),
      );
    }
    timer = Timer.periodic(const Duration(seconds: 1), (_) {
      final next = widget.status();
      if (next < 0) {
        timer.cancel();
        Navigator.pop(context);
        return;
      }
      if (expires?.isBefore(DateTime.now()) == true) {
        setState(() {
          issued = null;
          expires = null;
          reveal = false;
          error = '密码已过期，请重新生成。';
        });
      }
      if (next != status) setState(() => status = next);
    });
  }

  @override
  void dispose() {
    timer.cancel();
    super.dispose();
  }

  void _generate() {
    try {
      final result = widget.issue(relay ? int.parse(widget.id) : 0);
      setState(() {
        issued = result;
        status = widget.status();
        expires = DateTime.now().add(const Duration(minutes: 10));
        error = null;
        reveal = false;
      });
    } catch (_) {
      setState(() => error = '请先选择局域网地址并开始普通桌面或窗口共享。');
    }
  }

  Widget _info(String label, String value, {bool secret = false}) => Padding(
    padding: const EdgeInsets.only(bottom: 10),
    child: Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(label, style: Theme.of(context).textTheme.bodySmall),
        Row(
          children: [
            Expanded(
              child: Text(
                secret && !reveal ? '••••  ••••  ••••' : value,
                style: const TextStyle(
                  fontSize: 18,
                  fontWeight: FontWeight.w600,
                ),
              ),
            ),
            if (secret)
              IconButton(
                tooltip: reveal ? '隐藏密码' : '显示密码',
                icon: Icon(
                  reveal
                      ? Icons.visibility_off_outlined
                      : Icons.visibility_outlined,
                ),
                onPressed: () => setState(() => reveal = !reveal),
              ),
            if (!secret)
              IconButton(
                tooltip: '复制$label',
                icon: const Icon(Icons.copy_outlined, size: 18),
                onPressed: () => Clipboard.setData(
                  ClipboardData(text: value.replaceAll(' ', '')),
                ),
              ),
          ],
        ),
      ],
    ),
  );
  @override
  Widget build(BuildContext context) => AlertDialog(
    scrollable: true,
    title: const PilotTitle(Icons.badge_outlined, 'ID 与密码'),
    content: SizedBox(
      width: 410,
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          SwitchListTile(
            contentPadding: EdgeInsets.zero,
            title: const Text('允许通过设备 ID 中继连接'),
            subtitle: Text(switch (status) {
              2 => '中继已上线',
              3 => '中继已配对',
              1 => '正在连接中继…',
              _ => '当前仅局域网直连',
            }),
            value: relay,
            onChanged: (v) => setState(() {
              relay = v;
              issued = null;
              reveal = false;
            }),
          ),
          if (relay) _info('本机 ID', groupCode(widget.id, 3)),
          if (issued?['fixed'] == true)
            const Text('普通共享永久密码已启用，重新生成只会更新一次性密码。'),
          if (issued != null) ...[
            _info('局域网地址', issued!['address']),
            _info('安全码', safetyCode(issued!['fingerprint'])),
            _info(
              '一次性密码 · 10 分钟内有效',
              groupCode(issued!['password'], 4),
              secret: true,
            ),
            const Text('请私下告知对方密码并核对安全码。共享整个桌面时，注意遮挡密码。'),
          ] else
            Text(
              relay
                  ? '生成密码后，本机会向中继登记设备 ID。停止共享即下线。'
                  : status > 0
                  ? '生成密码后将断开中继并切换为局域网直连。'
                  : '生成密码后，对方可以通过局域网地址登录。',
            ),
          const SizedBox(height: 8),
          const Text(
            '重新生成会替换旧密码。已发出的邀请和已登录的授权在停止共享时失效。',
            style: TextStyle(fontSize: 12),
          ),
          if (error != null)
            Text(
              error!,
              style: TextStyle(color: Theme.of(context).colorScheme.error),
            ),
        ],
      ),
    ),
    actions: [
      TextButton(
        onPressed: () => Navigator.pop(context),
        child: const Text('关闭'),
      ),
      FilledButton(
        onPressed: _generate,
        child: Text(issued == null ? '生成密码' : '重新生成'),
      ),
    ],
  );
}
