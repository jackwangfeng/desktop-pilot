import 'dart:async';
import 'dart:convert';
import 'package:flutter/services.dart';
import 'connections.dart';
import 'connection_home.dart';
import 'file_transfer.dart';
import 'dart:ffi';
import 'dart:io';
import 'dart:isolate';
import 'package:flutter/material.dart';
import 'client_native.dart';
import 'access_dialog.dart';
import 'share_settings.dart';
import 'local_request.dart';
import 'password_login.dart';
export 'client_native.dart' show connectionError;

bool _remoteKeyboard = false;
void setRemoteKeyboard(bool active) {
  if (!Platform.isWindows || _remoteKeyboard == active) return;
  final lib = DynamicLibrary.executable();
  if (!lib.providesSymbol('pilot_remote_keyboard')) return;
  lib.lookupFunction<Void Function(Int32), void Function(int)>(
    'pilot_remote_keyboard',
  )(active ? 1 : 0);
  _remoteKeyboard = active;
}

final fullscreen = ValueNotifier(false);
bool get canFullscreen =>
    Platform.isWindows &&
    DynamicLibrary.executable().providesSymbol('pilot_fullscreen');
void toggleFullscreen() {
  if (!canFullscreen) return;
  DynamicLibrary.executable()
      .lookupFunction<Void Function(Int32), void Function(int)>(
        'pilot_fullscreen',
      )(fullscreen.value ? 0 : 1);
  fullscreen.value = !fullscreen.value;
}

VoidCallback? onFirstFrame;
VoidCallback? _replaceInvite;
VoidCallback? get replaceInvite =>
    (endpoint.startsWith('pilot+tls://') || relayMatch(endpoint) != null)
    ? _replaceInvite
    : null;

Widget desktopShell(Widget viewer) => _Desktop(viewer: viewer);

final _host = DynamicLibrary.open(
  File(Platform.resolvedExecutable).uri
      .resolve(
        Platform.isMacOS
            ? '../Frameworks/libpilot_host.dylib'
            : 'pilot_windows.dll',
      )
      .toFilePath(),
);

Map<String, dynamic> _result(Pointer<Uint8> ptr) {
  if (ptr == nullptr) throw StateError('host_error');
  try {
    int n = 0;
    while (ptr[n] != 0) {
      n++;
    }
    final reply =
        jsonDecode(utf8.decode(ptr.asTypedList(n))) as Map<String, dynamic>;
    if (reply['ok'] != true) throw StateError(reply['error'] ?? 'host_error');
    return reply;
  } finally {
    _host.lookupFunction<
      Void Function(Pointer<Uint8>),
      void Function(Pointer<Uint8>)
    >('host_free')(ptr);
  }
}

class _Desktop extends StatefulWidget {
  const _Desktop({required this.viewer});
  final Widget viewer;
  @override
  State<_Desktop> createState() => _DesktopState();
}

enum _Scope {
  window('单个窗口'),
  windows('所有可见窗口'),
  desktop('整个桌面');

  const _Scope(this.label);
  final String label;
}

class _DesktopState extends State<_Desktop> {
  static const _window = MethodChannel('desktop_pilot/window');
  NativeCallable<Void Function()>? _closeListener;

  void _windowClosed() {
    if (mounted && connected) _disconnect();
  }

  void _onClose(Pointer<NativeFunction<Void Function()>> callback) {
    DynamicLibrary.executable().lookupFunction<
      Void Function(Pointer<NativeFunction<Void Function()>>),
      void Function(Pointer<NativeFunction<Void Function()>>)
    >('pilot_on_close')(callback);
  }

  String? sharing;
  _Scope shareScope = _Scope.window;
  String monitorLabel = '';
  bool shareWrite = false;
  bool shareAudio = false;
  bool shareClipboard = false;
  DialogRoute<void>? sharePanel;
  static const stopHint = '在本机按 Ctrl+Alt+F10 可紧急停止共享';
  String get shareMode =>
      (shareWrite ? '允许控制' : '只读') +
      (shareAudio ? ' · 系统声音' : '') +
      (shareClipboard ? ' · 文本剪贴板' : '');
  bool get aiActive => sharing?.startsWith('pilot+ai://') == true;
  bool get desktopActive => sharing != null && shareScope == _Scope.desktop;

  bool macSharing = false;
  Timer? sharePoll;
  bool get active => sharing != null || macSharing;
  final recent = Connections.local()..load();
  final fieldFocus = FocusNode();
  String? expectedHost;
  late final String? deviceId = supportsSharing ? localDeviceId() : null;
  bool macDirect = false;
  int _relayStatus() {
    if (!active || aiActive) return -1;
    return _host.lookupFunction<Int32 Function(), int Function()>(
      Platform.isMacOS ? 'pilot_relay_status' : 'host_relay_status',
    )();
  }

  Map<String, dynamic> _issue(int id) {
    final ptr = _host
        .lookupFunction<
          Pointer<Uint8> Function(Uint32),
          Pointer<Uint8> Function(int)
        >(Platform.isMacOS ? 'pilot_access' : 'host_access')(id);
    if (!Platform.isMacOS) return _result(ptr);
    if (ptr == nullptr) throw StateError('not_sharing');
    try {
      var n = 0;
      while (n < 4096 && ptr[n] != 0) {
        n++;
      }
      final data =
          jsonDecode(utf8.decode(ptr.asTypedList(n))) as Map<String, dynamic>;
      if (data['ok'] != true) throw StateError('not_sharing');
      return data;
    } finally {
      _host.lookupFunction<
        Void Function(Pointer<Uint8>),
        void Function(Pointer<Uint8>)
      >('pilot_access_free')(ptr);
    }
  }

  Map<String, dynamic>? accessInfo;
  int relayState = 0;
  late Map<String, dynamic> preferences = _readPreferences();
  Map<String, dynamic> _readPreferences() {
    try {
      return nativeRequest('dp_settings', 'read');
    } catch (_) {
      return {'error': 'settings'};
    }
  }

  String get previewAddress {
    final ips = preferences['ips'] as List?;
    if (ips == null || ips.isEmpty) return '';
    return '${ips.first}:${preferences['port']}';
  }

  Future<void> _editSettings() async {
    final current = _readPreferences();
    if (current['error'] != null || current['port'] == null) {
      _error('无法读取共享设置。');
      return;
    }
    final next = await showDialog<Map<String, dynamic>>(
      context: context,
      barrierDismissible: false,
      builder: (_) => ShareSettings(
        port: current['port'],
        fixed: current['fixed'] == true,
        active: active,
        startup: current['startup'],
        ips: (current['ips'] as List)
            .cast<String>()
            .where(privateAddress)
            .toList(),
      ),
    );
    if (next != null && mounted) {
      setState(() {
        preferences = next;
        accessInfo?['fixed'] = next['fixed'];
      });
      _error('连接设置已保存');
    }
  }

  Map<String, dynamic> _generate(int id) {
    final next = _issue(id);
    setState(() {
      accessInfo = next;
      relayState = _relayStatus();
    });
    return next;
  }

  void _refreshPassword(bool relay) {
    try {
      _generate(relay ? int.parse(deviceId!) : 0);
      _error('已生成新的临时密码');
    } catch (_) {
      _error('请先开启局域网共享。');
    }
  }

  void _syncAccess() {
    if (!mounted) return;
    final lan = macDirect || sharing?.startsWith('pilot+tls://') == true;
    if (!lan) {
      if (accessInfo != null) setState(() => accessInfo = null);
      return;
    }
    try {
      final current = _issue(0xffffffff);
      final status = _relayStatus();
      if (accessInfo?['fingerprint'] != current['fingerprint']) {
        _generate(status > 0 ? int.parse(deviceId!) : 0);
        return;
      }
      final remaining = current['remaining'] as int;
      if (accessInfo?['viewers'] != current['viewers'] ||
          accessInfo?['fixed'] != current['fixed'] ||
          relayState != status ||
          remaining != accessInfo?['remaining']) {
        setState(() {
          relayState = status;
          accessInfo = {
            ...current,
            if (remaining > 0) 'password': accessInfo?['password'],
          };
        });
      }
    } catch (_) {
      if (accessInfo != null) setState(() => accessInfo = null);
    }
  }

  Widget _accessButton() => OutlinedButton.icon(
    onPressed: () => showDialog<void>(
      context: context,
      builder: (_) => AccessDialog(
        id: deviceId!,
        initial: accessInfo?['password'] == null ? null : accessInfo,
        issue: _generate,
        status: _relayStatus,
      ),
    ),
    icon: const Icon(Icons.key_rounded),
    label: const Text('ID 与密码'),
  );

  bool get supportsSharing => Platform.isMacOS || Platform.isWindows;

  void _observed() {
    if (connected &&
        (endpoint.startsWith('pilot+tls://') || relayMatch(endpoint) != null)) {
      recent.remember(endpoint);
    }
  }

  bool connected = endpoint.isNotEmpty;
  final address = TextEditingController();

  @override
  void initState() {
    super.initState();
    if (Platform.isMacOS) {
      _window.setMethodCallHandler((call) async {
        if (call.method == 'disconnectViewer') _windowClosed();
      });
    } else if (Platform.isWindows &&
        DynamicLibrary.executable().providesSymbol('pilot_on_close')) {
      _closeListener = NativeCallable<Void Function()>.listener(_windowClosed);
      _closeListener!.keepIsolateAlive = false;
      _onClose(_closeListener!.nativeFunction);
    }
    onFirstFrame = _observed;
    _replaceInvite = () {
      if (fullscreen.value) toggleFullscreen();
      setState(() {
        recent.expire(relayMatch(endpoint)?[1] ?? Uri.parse(endpoint).host);
        connected = false;
        endpoint = '';
        expectedHost = null;
        address.clear();
      });
      fieldFocus.requestFocus();
    };
    if (Platform.isMacOS && Platform.environment['PILOT_SHOW_SHARE'] == '1') {
      WidgetsBinding.instance.addPostFrameCallback((_) => _share());
    } else if (supportsSharing && !connected) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (!mounted || connected || active || preferences['fixed'] != true) {
          return;
        }
        final startup = preferences['startup'] as Map<String, dynamic>?;
        if (startup != null) _share(startup: startup);
      });
    }
  }

  @override
  void dispose() {
    if (Platform.isMacOS) _window.setMethodCallHandler(null);
    if (_closeListener != null) {
      _onClose(nullptr);
      _closeListener!.close();
    }
    onFirstFrame = null;
    _replaceInvite = null;
    sharePoll?.cancel();
    fieldFocus.dispose();
    address.dispose();
    if (sharing != null) _stop();
    super.dispose();
  }

  void _stop() {
    if (Platform.isMacOS) {
      _host.lookupFunction<Void Function(), void Function()>(
        'pilot_stop_share',
      )();
      accessInfo = null;
      macSharing = false;
      macDirect = false;
      return;
    }
    _host.lookupFunction<Void Function(), void Function()>('host_stop')();
    _clearSharing();
  }

  void _clearSharing() {
    sharePoll?.cancel();
    sharePoll = null;
    accessInfo = null;
    sharing = null;
    shareScope = _Scope.window;
    monitorLabel = '';
    shareWrite = false;
    shareAudio = false;
    shareClipboard = false;
  }

  void _watchSharing() {
    final query = _host.lookupFunction<Int32 Function(), int Function()>(
      'host_active',
    );
    sharePoll = Timer.periodic(const Duration(milliseconds: 500), (_) {
      if (!mounted) return;
      if (query() != 0) {
        _syncAccess();
        return;
      }
      setState(_clearSharing);
      final panel = sharePanel;
      if (panel != null && panel.isActive) {
        panel.navigator?.removeRoute(panel);
      }
      _error('共享已停止，邀请链接已失效。');
    });
  }

  bool loadingOptions = false;

  static (List, Set<String>, List) _windowsOptions() {
    final windows = _options(
      'host_list',
      'windows',
    ).where((w) => w['fits'] != false).toList();
    final addresses = _options(
      'host_addresses',
      'addresses',
    ).cast<String>().toSet();
    return (windows, addresses, _options('host_monitors', 'monitors'));
  }

  static List _options(String symbol, String key) {
    try {
      return _result(
            _host.lookupFunction<
              Pointer<Uint8> Function(),
              Pointer<Uint8> Function()
            >(symbol)(),
          )[key]
          as List;
    } on StateError {
      // A missing network interface or window should not disable local capture.
      return const [];
    }
  }

  void _error(String message) {
    ScaffoldMessenger.of(
      context,
    ).showSnackBar(SnackBar(content: Text(message)));
  }

  static bool privateAddress(String address) {
    final octets = InternetAddress(address).rawAddress;
    return octets.length == 4 &&
        (octets[0] == 10 ||
            (octets[0] == 192 && octets[1] == 168) ||
            (octets[0] == 172 && octets[1] >= 16 && octets[1] <= 31));
  }

  static int _bind(String ip) =>
      InternetAddress(ip).rawAddress.fold<int>(0, (a, b) => (a << 8) | b);
  void _started(Map<String, dynamic> startup) {
    _syncAccess();
    if (startup['relay'] == true) {
      try {
        _generate(int.parse(deviceId!));
      } catch (_) {
        _error('主显示器已共享，但 ID 中继启动失败。');
        return;
      }
    }
    _error(
      startup['control'] == true ? '已自动共享主显示器，允许远程控制。' : '已自动共享主显示器，仅允许查看。',
    );
  }

  Future<void> _share({Map<String, dynamic>? startup}) async {
    try {
      final automatic = startup != null;
      final String? requested = startup?['ip'];
      if (automatic &&
          (active ||
              requested == null ||
              !privateAddress(requested) ||
              !(preferences['ips'] as List).contains(requested))) {
        _error('未自动共享，请检查「密码与端口」中的局域网地址。');
        return;
      }
      if (Platform.isMacOS) {
        if (automatic) {
          final start = _host
              .lookupFunction<
                Int32 Function(Uint32, Int32, Int32),
                int Function(int, int, int)
              >('pilot_start_primary');
          if (start(
                _bind(requested!),
                startup['control'] == true ? 1 : 0,
                startup['copyOut'] == true ? 1 : 0,
              ) !=
              1) {
            _error('自动共享失败，请检查录屏和控制权限、主显示器及端口。');
            return;
          }
          setState(() {
            macSharing = true;
            macDirect = true;
          });
          _started(startup);
        } else {
          _host.lookupFunction<Void Function(), void Function()>(
            'pilot_show_share',
          )();
        }
        final query = _host.lookupFunction<Int32 Function(), int Function()>(
          'pilot_share_active',
        );
        sharePoll ??= Timer.periodic(const Duration(seconds: 1), (_) {
          final enabled = query() == 1;
          final direct =
              enabled &&
              _host.lookupFunction<Int32 Function(), int Function()>(
                    'pilot_relay_status',
                  )() >=
                  0;
          if (mounted && (enabled != macSharing || direct != macDirect)) {
            setState(() {
              macSharing = enabled;
              macDirect = direct;
              if (!enabled) preferences = _readPreferences();
            });
          }
          _syncAccess();
        });
        return;
      }
      if (sharing == null) {
        if (loadingOptions) return;
        setState(() => loadingOptions = true);
        final (List, Set<String>, List) options;
        try {
          options = await Isolate.run(_windowsOptions);
        } finally {
          if (mounted) setState(() => loadingOptions = false);
        }
        if (!mounted) return;
        final (choices, ips, monitors) = options;
        if (choices.isEmpty && monitors.isEmpty) {
          _error('未找到可共享的显示器或窗口。请检查桌面状态后重试。');
          return;
        }
        String label(int index) {
          final m = monitors[index];
          final size = m['size'];
          final origin = m['origin'];
          return "${m['primary'] ? '主显示器' : '副显示器'} · ${size[0]}×${size[1]} · (${origin[0]}, ${origin[1]})";
        }

        int monitor = monitors.indexWhere((m) => m['primary'] == true);
        if (automatic &&
            (monitor < 0 || !ips.contains(requested) || active || connected)) {
          _error('未自动共享，请检查主显示器和局域网地址。');
          return;
        }
        if (monitor < 0) monitor = 0;
        final preferDesktop =
            monitors.isNotEmpty && (ips.isNotEmpty || choices.isEmpty);
        String? ip = preferDesktop ? ips.firstOrNull : null;
        int xid = choices.isEmpty ? 0 : choices.first['xid'];
        var scope = preferDesktop ? _Scope.desktop : _Scope.window;
        bool write = false;
        bool ai = false;
        bool audio = false;
        bool clipboard = false;
        if (automatic) {
          ip = requested;
          scope = _Scope.desktop;
          write = startup['control'] == true;
        }
        final ok =
            automatic ||
            (await showDialog<bool>(
                  context: context,
                  builder: (ctx) => StatefulBuilder(
                    builder: (ctx, update) {
                      final entire = scope == _Scope.desktop;
                      return AlertDialog(
                        title: const Text('共享本机'),
                        content: SingleChildScrollView(
                          child: SizedBox(
                            width: 440,
                            child: Column(
                              mainAxisSize: MainAxisSize.min,
                              crossAxisAlignment: CrossAxisAlignment.start,
                              children: [
                                SegmentedButton<_Scope>(
                                  expandedInsets: EdgeInsets.zero,
                                  segments: [
                                    ButtonSegment(
                                      value: _Scope.window,
                                      label: const Text('窗口'),
                                      icon: const Icon(Icons.web_asset),
                                      enabled: choices.isNotEmpty,
                                    ),
                                    ButtonSegment(
                                      value: _Scope.desktop,
                                      enabled: monitors.isNotEmpty,
                                      label: const Text('桌面'),
                                      icon: const Icon(
                                        Icons.desktop_windows_outlined,
                                      ),
                                    ),
                                  ],
                                  selected: {
                                    entire ? _Scope.desktop : _Scope.window,
                                  },
                                  onSelectionChanged: (v) => update(() {
                                    scope = v.single;
                                    ip = scope == _Scope.desktop
                                        ? ip ?? ips.firstOrNull
                                        : null;
                                    write = false;
                                    ai = false;
                                    audio = false;
                                    clipboard = false;
                                  }),
                                ),
                                const SizedBox(height: 16),
                                if (entire) ...[
                                  DropdownButton<int>(
                                    isExpanded: true,
                                    value: monitor,
                                    items: [
                                      for (var i = 0; i < monitors.length; i++)
                                        DropdownMenuItem(
                                          value: i,
                                          child: Text(
                                            label(i),
                                            overflow: TextOverflow.ellipsis,
                                          ),
                                        ),
                                    ],
                                    onChanged: (v) => update(() {
                                      monitor = v!;
                                      write = false;
                                      audio = false;
                                      clipboard = false;
                                    }),
                                  ),
                                  const Text(
                                    '共享所选显示器的全部内容，包括通知和新打开的窗口。键盘跟随系统焦点，可能作用于其他屏幕。',
                                  ),
                                  const SizedBox(height: 8),
                                  const Text(
                                    stopHint,
                                    style: TextStyle(color: Color(0xff75e4c9)),
                                  ),
                                ] else
                                  DropdownButton<int>(
                                    isExpanded: true,
                                    value: xid,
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
                                    onChanged: (v) => update(() {
                                      xid = v!;
                                      ai = false;
                                      write = false;
                                    }),
                                  ),
                                const SizedBox(height: 12),
                                DropdownButton<String>(
                                  isExpanded: true,
                                  value: ip ?? '',
                                  items: [
                                    for (final host in ips)
                                      DropdownMenuItem(
                                        value: host,
                                        child: Text('局域网直连 · $host'),
                                      ),
                                    const DropdownMenuItem(
                                      value: '',
                                      child: Text('仅本机 / 手动转发'),
                                    ),
                                  ],
                                  onChanged: (v) => update(() {
                                    ip = v == '' ? null : v;
                                    if (ip != null && !entire) {
                                      scope = _Scope.window;
                                    }
                                    write = false;
                                    ai = false;
                                    audio = false;
                                    clipboard = false;
                                  }),
                                ),
                                if (ip != null && !ai)
                                  Text(
                                    "直连端口 ${preferences['port'] ?? defaultDirectPort} · ${preferences['fixed'] == true ? '固定密码和临时密码' : '临时密码'}",
                                  ),
                                if (ips.isEmpty)
                                  const Text('未找到可用的局域网 IPv4 地址'),
                                if (entire && ip == null)
                                  const Text('本机连接仅支持查看桌面。选择局域网地址后可授权控制。')
                                else if (!entire && ip != null) ...[
                                  CheckboxListTile(
                                    title: const Text('创建 AI 专用邀请'),
                                    subtitle: const Text(
                                      '分享此窗口的画面、控件名称、类型、状态和位置。有效期 15 分钟。',
                                    ),
                                    value: ai,
                                    onChanged: (v) => update(() {
                                      ai = v!;
                                      write = false;
                                    }),
                                  ),
                                  if (ai)
                                    CheckboxListTile(
                                      title: const Text('允许 AI 填写文本和点击控件'),
                                      subtitle: const Text(
                                        '操作可能提交表单或修改文件。默认只读。',
                                      ),
                                      value: write,
                                      onChanged: (v) =>
                                          update(() => write = v!),
                                    )
                                  else
                                    const Text('普通邀请仅共享所选窗口的画面。'),
                                ] else ...[
                                  if (!entire)
                                    CheckboxListTile(
                                      value: scope == _Scope.windows,
                                      onChanged: (v) => update(
                                        () => scope = v!
                                            ? _Scope.windows
                                            : _Scope.window,
                                      ),
                                      title: const Text('共享所有可见窗口（含新窗口）'),
                                    ),
                                  if (entire && ip != null)
                                    CheckboxListTile(
                                      value: audio,
                                      onChanged: (v) =>
                                          update(() => audio = v!),
                                      title: const Text('共享系统声音'),
                                      subtitle: const Text(
                                        '包括默认输出设备上的通话和通知，不采集麦克风',
                                      ),
                                    ),
                                  CheckboxListTile(
                                    value: write,
                                    onChanged: (v) => update(() {
                                      write = v!;
                                      if (!write) clipboard = false;
                                    }),
                                    title: Text(entire ? '允许远程控制整个桌面' : '允许操作'),
                                    subtitle: Text(
                                      entire
                                          ? '对方可以使用鼠标和键盘操作本机应用'
                                          : '允许切换焦点、修改文字和点击控件',
                                    ),
                                  ),
                                  if (entire && ip != null && write)
                                    CheckboxListTile(
                                      value: clipboard,
                                      onChanged: (v) =>
                                          update(() => clipboard = v!),
                                      title: const Text('允许读写文本剪贴板'),
                                      subtitle: const Text(
                                        '对方可手动获取或覆盖剪贴板文本，包括密码和验证码',
                                      ),
                                    ),
                                ],
                              ],
                            ),
                          ),
                        ),
                        actions: [
                          TextButton(
                            onPressed: () => Navigator.pop(ctx),
                            child: const Text('取消'),
                          ),
                          FilledButton(
                            onPressed: () => Navigator.pop(ctx, true),
                            child: Text(
                              ai
                                  ? (write ? '创建 AI 操作邀请' : '创建 AI 只读邀请')
                                  : ip != null
                                  ? (write ? '局域网共享并允许控制' : '局域网只读共享')
                                  : (write ? '开始共享' : '只读共享'),
                            ),
                          ),
                        ],
                      );
                    },
                  ),
                ) ??
                false);
        if (!ok || !mounted) return;
        final entire = scope == _Scope.desktop;
        ai = ai && scope == _Scope.window && ip != null;
        write = write && (ai || (entire ? ip != null : ip == null));
        if (ai) {
          final title = choices.firstWhere((w) => w['xid'] == xid)['title'];
          final confirmed = await showDialog<bool>(
            context: context,
            builder: (ctx) => AlertDialog(
              title: Text(write ? '允许 AI 操作窗口？' : '共享给 AI 查看？'),
              scrollable: true,
              content: SizedBox(
                width: 400,
                child: Text(
                  '窗口 #$xid  $title\n\nAI 将获取画面、控件名称、类型、状态和位置。画面与标签可能含敏感信息。'
                  '${write ? '\nAI 可填写文本和点击控件，包括提交表单。' : ''}\n\n仅限一个客户端，15 分钟后失效。$stopHint。',
                ),
              ),
              actions: [
                TextButton(
                  autofocus: true,
                  onPressed: () => Navigator.pop(ctx),
                  child: const Text('取消'),
                ),
                FilledButton(
                  onPressed: () => Navigator.pop(ctx, true),
                  child: Text(write ? '允许 AI 操作' : '只读共享'),
                ),
              ],
            ),
          );
          if (!mounted || confirmed != true) return;
        }
        if (!automatic && entire && write) {
          final allow = await showDialog<bool>(
            context: context,
            builder: (ctx) => AlertDialog(
              title: const Text('允许控制整个桌面？'),
              scrollable: true,
              content: SizedBox(
                width: 400,
                child: Text(
                  '${label(monitor)}\n获得邀请链接的人可以操作鼠标和键盘、打开文件或修改系统设置。请只将链接发给你信任的人。'
                  '${clipboard ? '\n\n已允许读写文本剪贴板，可能包含密码或验证码。' : ''}\n\n$stopHint。',
                ),
              ),
              actions: [
                TextButton(
                  autofocus: true,
                  onPressed: () => Navigator.pop(ctx),
                  child: const Text('取消'),
                ),
                FilledButton(
                  onPressed: () => Navigator.pop(ctx, true),
                  child: const Text('允许控制并共享'),
                ),
              ],
            ),
          );
          if (allow != true || !mounted) return;
        }
        final bind = ip == null ? 0 : _bind(ip!);
        final Pointer<Uint8> result;
        if (entire) {
          final startMonitor = _host
              .lookupFunction<
                Pointer<Uint8> Function(Uint64, Uint32),
                Pointer<Uint8> Function(int, int)
              >('host_start_monitor');
          result = startMonitor(monitors[monitor]['key'], write ? 1 : 0);
        } else {
          final start = _host
              .lookupFunction<
                Pointer<Uint8> Function(Uint32, Uint32, Uint32),
                Pointer<Uint8> Function(int, int, int)
              >(ai ? 'host_start_ai' : 'host_start');
          result = start(
            xid,
            ai ? bind : (scope == _Scope.windows ? 1 : 0),
            write ? 1 : 0,
          );
        }
        var uri = _result(result)['uri'] as String;
        if (ip != null && !ai) {
          try {
            final direct = _host
                .lookupFunction<
                  Pointer<Uint8> Function(Uint32),
                  Pointer<Uint8> Function(int)
                >('host_direct');
            uri = _result(direct(bind))['uri'] as String;
            if (entire && write && clipboard) {
              final enable = _host
                  .lookupFunction<
                    Pointer<Uint8> Function(),
                    Pointer<Uint8> Function()
                  >('host_clipboard');
              _result(enable());
            }
            if (entire && audio) {
              final enableAudio = _host
                  .lookupFunction<
                    Pointer<Uint8> Function(),
                    Pointer<Uint8> Function()
                  >('host_audio');
              _result(enableAudio());
            }
          } catch (_) {
            _stop();
            rethrow;
          }
        }
        try {
          _watchSharing();
        } catch (_) {
          _stop();
          rethrow;
        }
        setState(() {
          sharing = uri;
          shareScope = scope;
          monitorLabel = entire ? label(monitor) : '';
          shareWrite = write;
          shareAudio = audio && entire && ip != null;
          shareClipboard = clipboard && write && entire && ip != null;
        });
      }
      if (!mounted) return;
      if (automatic) {
        _started(startup);
        return;
      }
      _syncAccess();
      final invitation = sharing!;
      final aiInvite = aiActive;
      final lan = invitation.startsWith('pilot+tls://')
          ? Uri.parse(invitation)
          : null;
      final browserLink = lan == null
          ? null
          : 'https://${lan.authority}/#web=${lan.fragment.split('.').last}';
      Future<void> copyLink(BuildContext ctx, String link) async {
        if (sharing != invitation) return;
        await Clipboard.setData(ClipboardData(text: link));
        if (sharing != invitation ||
            !ctx.mounted ||
            ModalRoute.of(ctx)?.isCurrent != true) {
          return;
        }
        Navigator.pop(ctx);
        if (mounted) _error(link == invitation ? '邀请链接已复制' : '浏览器链接已复制');
      }

      final panel = DialogRoute<void>(
        context: context,
        builder: (ctx) => AlertDialog(
          scrollable: true,
          title: Text('正在共享 · ${shareScope.label}'),
          content: SizedBox(
            width: 440,
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(
                  aiInvite
                      ? 'AI 专用 · $shareMode · 15 分钟有效 · ${Uri.parse(invitation).host}'
                      : invitation.startsWith('pilot+tls://')
                      ? '局域网直连 · $shareMode    ${Uri.parse(invitation).host}'
                      : '仅本机或手动转发 · $shareMode',
                ),
                if (desktopActive) Text(monitorLabel),
                if (desktopActive || aiActive) ...[
                  const SizedBox(height: 12),
                  const Text(
                    stopHint,
                    style: TextStyle(color: Color(0xff75e4c9)),
                  ),
                ],
                const SizedBox(height: 12),
                const Text('仅发给可信设备。停止共享后链接失效。'),
                const SizedBox(height: 16),
                Wrap(
                  spacing: 10,
                  runSpacing: 8,
                  children: [
                    FilledButton.tonalIcon(
                      icon: const Icon(Icons.copy),
                      label: Text(aiInvite ? '复制 AI 邀请' : '复制邀请链接'),
                      onPressed: () => copyLink(ctx, invitation),
                    ),
                    if (lan != null) _accessButton(),
                    if (browserLink != null)
                      FilledButton.tonalIcon(
                        icon: const Icon(Icons.language),
                        label: const Text('复制浏览器链接'),
                        onPressed: () => copyLink(ctx, browserLink),
                      ),
                  ],
                ),
                if (lan != null) ...[
                  const SizedBox(height: 16),
                  const Text('浏览器首次连接时，请核对证书 SHA-256 指纹'),
                  const SizedBox(height: 6),
                  SelectableText(
                    lan.fragment.split('.').first.toUpperCase(),
                    style: const TextStyle(
                      fontSize: 13,
                      color: Color(0xff75e4c9),
                    ),
                  ),
                ],
              ],
            ),
          ),
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(ctx),
              child: const Text('关闭面板，继续共享'),
            ),
            FilledButton(
              onPressed: () {
                setState(_stop);
                Navigator.pop(ctx);
              },
              child: const Text('停止共享'),
            ),
          ],
        ),
      );
      sharePanel = panel;
      await Navigator.of(context, rootNavigator: true).push(panel);
      if (sharePanel == panel) sharePanel = null;
    } catch (error) {
      if (mounted) {
        _error(
          error is StateError && error.message == 'shortcut_busy'
              ? 'Ctrl+Alt+F10 正被其他程序使用，请释放该快捷键后重试。'
              : error is StateError && error.message == 'port_in_use'
              ? '直连端口已被占用，请在「密码与端口」里修改。'
              : error is StateError && error.message == 'display_changed'
              ? '显示器配置已变化，请重新选择并共享。'
              : error is StateError && error.message == 'audio_unavailable'
              ? '无法采集系统声音，请检查默认播放设备，或取消声音共享后重试。'
              : '无法共享，请检查窗口和系统权限。',
        );
      }
    }
  }

  Future<void> _connect([String? invitation]) async {
    var value = invitation ?? address.text.trim();
    final target = loginTarget(value);
    if (expectedHost != null &&
        invitation == null &&
        (target?.split(':').first ??
                relayMatch(value)?[1] ??
                Uri.tryParse(value)?.host) !=
            expectedHost) {
      _error('邀请地址和所选设备不一致。请确认设备或取消选择。');
      return;
    }
    if (target != null) {
      if (target == deviceId) {
        _error('请输入对方的设备 ID。');
        return;
      }
      final link = await showDialog<String>(
        barrierDismissible: false,
        context: context,
        builder: (_) => LoginDialog(target),
      );
      if (!mounted || link == null) return;
      value = link;
    }
    if (!validEndpoint(value)) {
      _error('请输入 9 位设备 ID、局域网 IP 或完整邀请链接。');
      return;
    }
    setState(() {
      endpoint = value;
      connected = true;
      address.clear();
      expectedHost = null;
    });
  }

  Widget _shareButton() => OutlinedButton.icon(
    onPressed: loadingOptions ? null : _share,
    icon: Icon(active ? Icons.sensors : Icons.screen_share_outlined),
    label: Text(
      loadingOptions
          ? '正在读取窗口和网卡…'
          : aiActive
          ? 'AI 共享 · $shareMode'
          : desktopActive
          ? '桌面共享 · $shareMode'
          : active
          ? '正在共享 · 管理'
          : '共享本机',
    ),
  );

  Widget _home() {
    return ConnectionHome(
      machine: Platform.localHostname,
      active: active,
      deviceId: deviceId,
      address: address,
      fieldFocus: fieldFocus,
      expectedHost: expectedHost,
      onDeselect: () => setState(() => expectedHost = null),
      onConnect: () => _connect(),
      hosts: recent.hosts,
      canResume: (host) => recent.invite(host) != null,
      onRemove: (host) => setState(() {
        recent.forget(host);
        if (expectedHost == host) expectedHost = null;
      }),
      onSelect: (host) {
        final previous = recent.invite(host);
        if (previous != null) {
          _connect(previous);
          return;
        }
        if (RegExp(r'^\d{9}$').hasMatch(host)) {
          setState(() => expectedHost = null);
          address.text = host;
          _connect();
          return;
        }
        address.text = host;
        setState(() => expectedHost = host);
        _connect();
      },
      transfer: supportsSharing
          ? const FileTransferButton(labeled: true)
          : null,
      sharing: supportsSharing
          ? Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                HostAccess(
                  address: previewAddress,
                  active: active,
                  info: accessInfo,
                  fixed: accessInfo?['fixed'] ?? preferences['fixed'] == true,
                  relay: relayState,
                  edit: _editSettings,
                  issue: _refreshPassword,
                ),
                if (preferences['startup'] != null)
                  const Text('启动时自动共享主显示器', style: TextStyle(fontSize: 12)),
                _shareButton(),
                if (active) ...[
                  const SizedBox(height: 14),
                  if (desktopActive || aiActive)
                    const Text(
                      stopHint,
                      style: TextStyle(fontSize: 12, color: Color(0xff586b86)),
                    ),
                  TextButton.icon(
                    style: TextButton.styleFrom(
                      foregroundColor: const Color(0xffbe3737),
                    ),
                    onPressed: () => setState(_stop),
                    icon: const Icon(Icons.stop_screen_share_outlined),
                    label: const Text('停止共享'),
                  ),
                ],
              ],
            )
          : null,
    );
  }

  String get _peerLabel {
    if (endpoint.startsWith('pilot+relay://')) {
      final id = endpoint.substring('pilot+relay://'.length).split('#').first;
      return RegExp(r'^\d{9}$').hasMatch(id)
          ? '中继 · ${id.substring(0, 3)} ${id.substring(3, 6)} ${id.substring(6)}'
          : '中继连接';
    }
    if (endpoint.startsWith('pilot+tls://')) {
      return '局域网 · ${Uri.parse(endpoint).authority}';
    }
    return '本地连接';
  }

  @override
  Widget build(BuildContext context) {
    if (!connected) return Scaffold(body: _home());
    return Scaffold(
      backgroundColor: const Color(0xff0b131e),
      body: Column(
        children: [
          ValueListenableBuilder<bool>(
            valueListenable: fullscreen,
            builder: (_, full, bar) => full ? const SizedBox.shrink() : bar!,
            child: SafeArea(
              bottom: false,
              child: LayoutBuilder(
                builder: (_, box) {
                  final narrow = box.maxWidth < 530;
                  return Padding(
                    padding: const EdgeInsets.symmetric(horizontal: 10),
                    child: Row(
                      children: [
                        if (!narrow) ...[
                          const Icon(
                            Icons.desktop_windows_outlined,
                            color: Color(0xff75e4c9),
                            size: 17,
                          ),
                          const SizedBox(width: 8),
                        ],
                        Expanded(
                          child: Text(
                            _peerLabel,
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: const TextStyle(fontSize: 13),
                          ),
                        ),
                        if (canFullscreen)
                          IconButton(
                            tooltip: '全屏 / 退出全屏 F11',
                            onPressed: toggleFullscreen,
                            icon: const Icon(Icons.fullscreen),
                          ),
                        if (supportsSharing) ...[
                          const FileTransferButton(),
                          IconButton(
                            tooltip: macSharing
                                ? '正在共享 · 管理'
                                : active
                                ? '管理共享 · $shareMode'
                                : '共享本机',
                            onPressed: loadingOptions ? null : _share,
                            icon: Icon(
                              active
                                  ? Icons.sensors
                                  : Icons.screen_share_outlined,
                              color: active ? const Color(0xff75e4c9) : null,
                            ),
                          ),
                        ],
                        if (narrow)
                          IconButton(
                            tooltip: '断开查看',
                            onPressed: _disconnect,
                            icon: const Icon(
                              Icons.link_off,
                              color: Color(0xffffa6a6),
                            ),
                          )
                        else
                          TextButton.icon(
                            style: TextButton.styleFrom(
                              foregroundColor: const Color(0xffffa6a6),
                            ),
                            onPressed: _disconnect,
                            icon: const Icon(Icons.link_off, size: 18),
                            label: const Text('断开查看'),
                          ),
                      ],
                    ),
                  );
                },
              ),
            ),
          ),
          Expanded(child: widget.viewer),
        ],
      ),
    );
  }

  void _disconnect() {
    if (fullscreen.value) toggleFullscreen();
    setState(() {
      connected = false;
      endpoint = '';
    });
  }
}
