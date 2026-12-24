import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'pilot_theme.dart';

typedef AssistantData = Map<String, dynamic>;

class AssistantClient {
  Process? _child;
  bool _cancelled = false;
  void cancel() {
    _cancelled = true;
    _child?.kill();
  }

  Future<AssistantData> run([AssistantData? request]) async {
    final list = request == null;
    final dir = File(Platform.resolvedExecutable).parent;
    final tool = list ? 'pilot-cli' : 'pilot-agent';
    final path =
        '${dir.path}${Platform.pathSeparator}$tool${Platform.isWindows ? '.exe' : ''}';
    final child = await Process.start(
      path,
      list
          ? ['--local', 'list_windows']
          : ['--assist', if (request.containsKey('preview')) '--write'],
    );
    _child = child;
    if (_cancelled) child.kill();
    final out = child.stdout.transform(utf8.decoder).join();
    final err = child.stderr.drain<void>();
    try {
      if (!_cancelled && !list) {
        child.stdin.add(utf8.encode('${jsonEncode(request)}\n'));
      }
      await child.stdin.close();
      final results = await Future.wait<dynamic>([out, err, child.exitCode]);
      return jsonDecode(results.first as String) as AssistantData;
    } finally {
      _child = null;
      child.kill();
    }
  }
}

class LocalAssistantButton extends StatelessWidget {
  const LocalAssistantButton({super.key});
  @override
  Widget build(BuildContext context) => FloatingActionButton.small(
    tooltip: '本机助手',
    onPressed: () => showDialog<void>(
      context: context,
      barrierDismissible: false,
      builder: (_) => const LocalAssistant(),
    ),
    child: const Icon(Icons.auto_awesome_outlined),
  );
}

class LocalAssistant extends StatefulWidget {
  const LocalAssistant({super.key, this.createClient = AssistantClient.new});
  final AssistantClient Function() createClient;
  @override
  State<LocalAssistant> createState() => _LocalAssistantState();
}

class _LocalAssistantState extends State<LocalAssistant> {
  final command = TextEditingController();
  List<AssistantData> windows = [];
  AssistantData? selected, plan;
  AssistantClient? active;
  bool writing = false;
  String message = '';
  Timer? timer;
  bool get busy => active != null || timer != null;
  @override
  void initState() {
    super.initState();
    _run();
  }

  @override
  void dispose() {
    timer?.cancel();
    active?.cancel();
    command.dispose();
    super.dispose();
  }

  void _clear() {
    plan = null;
    message = '';
  }

  void _stop() {
    timer?.cancel();
    active?.cancel();
    setState(() {
      message = writing && timer == null
          ? '已请求停止。请检查目标窗口，已执行的步骤不会撤销。'
          : '已取消，未执行。';
      plan = null;
      timer = null;
      active = null;
      writing = false;
    });
  }

  Future<void> _run([AssistantData? req]) async {
    final client = widget.createClient();
    setState(() {
      active = client;
      if (!writing) _clear();
      if (req == null) {
        windows = [];
        selected = null;
      }
    });
    AssistantData r;
    try {
      r = await client.run(req).timeout(const Duration(seconds: 15));
    } catch (_) {
      client.cancel();
      r = {'error': 'unavailable'};
    }
    if (!mounted || client != active) return;
    setState(() {
      active = null;
      _clear();
      if (r['ok'] != true) {
        final error = r['error'];
        message = switch (error) {
          'user_takeover' => '目标应用正在使用中，已停止。',
          'unsupported_command' ||
          'invalid_sequence' ||
          'unsupported_button' ||
          'unsupported_field' => '请使用填写指令或点击预览、搜索等支持的按钮。',
          'preview_changed' ||
          'stale_controls' ||
          'window_changed' => '窗口或控件已变化，请重新预览。',
          'unavailable' => '无法运行助手，请检查安装包和本机权限。',
          'action_unavailable' ||
          'unsupported_control' => '控件不支持后台操作，请检查名称和控件类型。',
          _ => '无法完成操作（$error）',
        };
        if (writing) message += ' 请核对已执行的步骤。';
      } else if (req == null) {
        windows = (r['windows'] as List)
            .cast<AssistantData>()
            .where(
              (w) => w['pid'] != pid && w['fits'] == true && w['title'] != '',
            )
            .toList();
        if (windows.isEmpty) message = '没有可用窗口，请打开目标应用后刷新。';
      } else if (writing) {
        message = '已执行 ${r["acknowledged"]} 步，请检查目标窗口。';
      } else if (r['window']['pid'] == selected?['pid'] &&
          r['window']['title'] == selected?['title'] &&
          r['window']['xid'] == selected?['xid'] &&
          r['preview'] is String) {
        plan = r;
      } else {
        message = '窗口已变化，请刷新列表。';
      }
      writing = false;
    });
  }

  Future<void> _openChrome() async {
    // Isolate accessibility flags and cookies from the user's main profile.
    setState(() {
      selected = null;
      _clear();
      message = '正在打开独立 Chrome…';
    });
    final home = Platform.environment['HOME'];
    var opened = false;
    try {
      if (home != null && home.startsWith('/')) {
        final result = await Process.run('/usr/bin/open', [
          '-na',
          'Google Chrome',
          '--args',
          '--user-data-dir=$home/Library/Application Support/DesktopPilot/AssistantChrome',
          '--force-renderer-accessibility=complete',
          '--no-first-run',
          '--no-default-browser-check',
          'about:blank',
        ]);
        opened = result.exitCode == 0;
      }
    } on ProcessException {
      opened = false;
    }
    if (mounted && selected == null && !busy) {
      setState(
        () => message = opened
            ? '请在独立 Chrome 中打开页面，然后返回助手刷新窗口。'
            : '无法启动，请检查 Google Chrome 是否已安装。',
      );
    }
  }

  AssistantData _request() => {
    'window': selected!['xid'],
    'text': command.text,
  };
  void _confirm() {
    final req = {..._request(), 'preview': plan!['preview']};
    setState(() {
      writing = true;
      timer = Timer(const Duration(seconds: 3), () {
        timer = null;
        _run(req);
      });
    });
  }

  @override
  Widget build(BuildContext context) {
    final hint = Platform.isWindows ? '按 Win + H 启动系统听写' : '可使用系统听写快捷键输入';
    return CallbackShortcuts(
      bindings: {
        const SingleActivator(LogicalKeyboardKey.escape): () {
          if (busy) {
            _stop();
          } else {
            Navigator.pop(context);
          }
        },
      },
      child: AlertDialog(
        scrollable: true,
        title: const Text('本机助手'),
        content: SizedBox(
          width: 440,
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            mainAxisSize: MainAxisSize.min,
            children: [
              const Text('选择后台窗口，先预览再执行。仅填写空白输入框，请勿输入密码。', style: pilotNote),
              const SizedBox(height: 14),
              Row(
                children: [
                  Expanded(
                    child: DropdownButton<AssistantData>(
                      isExpanded: true,
                      value: selected,
                      hint: const Text('选择目标窗口'),
                      items: [
                        for (final w in windows)
                          DropdownMenuItem(
                            value: w,
                            child: Text(
                              '${w["title"]} · #${w["xid"]}',
                              overflow: TextOverflow.ellipsis,
                            ),
                          ),
                      ],
                      onChanged: busy
                          ? null
                          : (w) => setState(() {
                              selected = w;
                              _clear();
                            }),
                    ),
                  ),
                  IconButton(
                    tooltip: '刷新窗口',
                    onPressed: busy ? null : () => _run(),
                    icon: const Icon(Icons.refresh),
                  ),
                ],
              ),
              if (Platform.isMacOS)
                TextButton.icon(
                  onPressed: busy ? null : _openChrome,
                  icon: const Icon(Icons.open_in_new, size: 16),
                  label: const Text('打开独立 Chrome（不共享原登录状态）'),
                ),
              const SizedBox(height: 12),
              TextField(
                controller: command,
                enabled: !busy,
                onChanged: (_) => setState(_clear),
                decoration: const InputDecoration(
                  labelText: '操作指令',
                  hintText: '把城市填成深圳，然后点击预览',
                ),
              ),
              const SizedBox(height: 10),
              Text(hint, style: pilotNote),
              if (plan != null) ...[
                const Divider(height: 28),
                for (final a in plan!['actions'])
                  Padding(
                    padding: const EdgeInsets.only(bottom: 6),
                    child: Text(
                      a['op'] == 'set_text'
                          ? '填写「${a["name"]}」为「${a["value"]}」'
                          : '点击「${a["name"]}」',
                    ),
                  ),
              ],
              if (writing)
                TextField(
                  autofocus: true,
                  decoration: InputDecoration(
                    labelText: timer != null
                        ? '3 秒后执行，可输入或听写“停止”'
                        : '执行中，可输入或听写“停止”',
                  ),
                  onChanged: (s) {
                    if (RegExp(
                      r'^(停止|停下|取消|stop)[。.!！]?$',
                      caseSensitive: false,
                    ).hasMatch(s.trim())) {
                      _stop();
                    }
                  },
                ),
              if (message.isNotEmpty)
                Padding(
                  padding: const EdgeInsets.only(top: 12),
                  child: Text(message),
                ),
              if (busy)
                const Padding(
                  padding: EdgeInsets.only(top: 12),
                  child: LinearProgressIndicator(),
                ),
            ],
          ),
        ),
        actions: [
          if (busy)
            FilledButton(onPressed: _stop, child: const Text('停止 (Esc)'))
          else ...[
            TextButton(
              onPressed: () => Navigator.pop(context),
              child: const Text('关闭'),
            ),
            if (plan == null)
              FilledButton(
                onPressed: selected != null && command.text.trim().isNotEmpty
                    ? () => _run(_request())
                    : null,
                child: const Text('预览步骤'),
              )
            else
              FilledButton(onPressed: _confirm, child: const Text('确认执行')),
          ],
        ],
      ),
    );
  }
}
