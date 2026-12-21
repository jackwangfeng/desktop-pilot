import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'client_native.dart';
import 'password_login.dart';

class LoginDialog extends StatefulWidget {
  const LoginDialog(this.target, {super.key});
  final String target;
  @override
  State<LoginDialog> createState() => _LoginDialogState();
}

class _LoginDialogState extends State<LoginDialog> {
  final password = TextEditingController();
  String? pin, error;
  bool checked = false, busy = false, reveal = false;
  @override
  void initState() {
    super.initState();
    _probe();
  }

  @override
  void dispose() {
    password.dispose();
    super.dispose();
  }

  Future<void> _probe() async {
    setState(() {
      busy = true;
      pin = null;
      error = null;
      checked = false;
    });
    try {
      final value = await probeFingerprint(widget.target);
      if (mounted) setState(() => pin = value);
    } catch (e) {
      if (mounted) setState(() => error = connectionError(e));
    } finally {
      if (mounted) setState(() => busy = false);
    }
  }

  Future<void> _login() async {
    if (busy || !checked || pin == null) return;
    setState(() {
      busy = true;
      error = null;
    });
    try {
      final result = await passwordLogin(widget.target, pin!, password.text);
      if (mounted) Navigator.pop(context, result);
    } catch (e) {
      if (!mounted) return;
      password.clear();
      setState(() {
        error = connectionError(e);
        busy = false;
        if (e is StateError && e.message == 'tls_mismatch') {
          pin = null;
          checked = false;
        }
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
        title: Text(relay ? '通过设备 ID 连接' : '局域网直连'),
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
              if (pin != null) ...[
                const Text('请与共享方核对安全码，不一致时请取消。'),
                const SizedBox(height: 8),
                SelectableText(
                  safetyCode(pin!),
                  style: TextStyle(
                    color: Theme.of(context).colorScheme.primary,
                    fontSize: 19,
                    letterSpacing: 1.2,
                  ),
                ),
                CheckboxListTile(
                  contentPadding: EdgeInsets.zero,
                  controlAffinity: ListTileControlAffinity.leading,
                  value: checked,
                  onChanged: busy ? null : (v) => setState(() => checked = v!),
                  title: const Text('安全码与对方一致'),
                ),
                TextField(
                  controller: password,
                  autocorrect: false,
                  enableSuggestions: false,
                  obscureText: !reveal,
                  enabled: !busy,
                  onSubmitted: (_) => _login(),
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
              onPressed: busy || !checked ? null : _login,
              child: const Text('登录'),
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
    title: const Text('ID 与密码'),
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
