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
import 'pilot_theme.dart';
import 'client_native.dart';
import 'access_dialog.dart';
import 'share_settings.dart';
import 'windows_service.dart';
import 'resident_share.dart';
import 'pilot_update.dart';
import 'share_setup.dart';
import 'local_request.dart';
import 'local_assistant.dart';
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
bool Function(Object)? recoverLogin;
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

class _DesktopState extends State<_Desktop> {
  static const _window = MethodChannel('desktop_pilot/window');
  NativeCallable<Void Function()>? _closeListener;
  NativeCallable<Void Function()>? _serviceStop;
  Timer? _servicePoll;
  BrokerResult? _broker;
  bool _checkingService = false, _stoppingService = false;
  int _serviceEpoch = 0;

  int _serviceState() {
    if (!Platform.isWindows) return 0;
    final dll = DynamicLibrary.executable();
    if (!dll.providesSymbol('pilot_service_state')) return -1;
    return dll.lookupFunction<Int32 Function(), int Function()>(
      'pilot_service_state',
    )();
  }

  late int _scm = _serviceState();
  bool _parallel = false;
  bool get _managed => _scm != 0 || _parallel;
  bool get _listening =>
      _scm == 2 &&
      _broker?.state == BrokerState.running &&
      _broker?.endpoint != null;

  Future<void> _refreshService() async {
    if (!mounted ||
        !Platform.isWindows ||
        _checkingService ||
        _stoppingService) {
      return;
    }
    final state = _serviceState();
    if (state != _scm) {
      if (state != 0) {
        _cancelResident();
        if (active && !_parallel) _stop();
      }
      setState(() {
        _scm = state;
        _broker = null;
      });
    }
    if (!_managed) return;
    final epoch = ++_serviceEpoch;
    _checkingService = true;
    try {
      final result = await runBroker(
        BrokerAction.status,
        null,
        0,
        false,
        false,
      ).timeout(const Duration(seconds: 15));
      if (mounted && epoch == _serviceEpoch && _broker != result) {
        setState(() => _broker = result);
      }
    } catch (_) {
      if (mounted && epoch == _serviceEpoch && _broker != null) {
        setState(() => _broker = null);
      }
    } finally {
      _checkingService = false;
    }
  }

  Future<void> _quitClient() async {
    final finish = DynamicLibrary.executable()
        .lookupFunction<Void Function(Int32), void Function(int)>(
          'pilot_exit_result',
        );
    if (_stoppingService || !mounted) {
      finish(0);
      return;
    }
    ++_serviceEpoch;
    _stoppingService = true;
    var stopped = false;
    try {
      stopped = await quitBroker();
    } catch (_) {
      // The native runner restores the hidden window and reports the failure.
    } finally {
      _stoppingService = false;
      finish(stopped ? 1 : 0);
      if (!stopped) unawaited(_refreshService());
    }
  }

  Future<void> _stopService() async {
    if (!mounted || _stoppingService) return;
    ++_serviceEpoch;
    _stoppingService = true;
    try {
      final result = await disableBroker(context);
      if (mounted && result != null) {
        setState(() {
          _broker = result;
          _scm = _serviceState();
        });
        _error('常驻服务已停用，客户端仍可连接其他设备。');
      }
    } catch (e) {
      if (mounted) {
        _error(
          e is StateError && e.message == '24'
              ? '已取消管理员授权。'
              : '未确认服务已停止，请检查常驻服务状态。',
        );
      }
    } finally {
      _stoppingService = false;
      unawaited(_refreshService());
    }
  }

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
  ShareScope shareScope = ShareScope.window;
  String monitorLabel = '';
  bool shareWrite = false;
  bool shareAudio = false;
  bool shareClipboard = false;
  bool shareCopies = false;
  String? _liveCopyIp;
  DialogRoute<void>? sharePanel;
  static const stopHint = '在本机按 Ctrl+Alt+F10 可紧急停止共享';
  String get shareMode =>
      (shareWrite ? '允许控制' : '只读') +
      (shareAudio ? ' · 系统声音' : '') +
      (shareCopies ? ' · 自动发送复制文本' : '') +
      (shareClipboard ? ' · 文本剪贴板' : '');
  bool get aiActive => sharing?.startsWith('pilot+ai://') == true;
  bool get desktopActive => sharing != null && shareScope == ShareScope.desktop;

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

  void _setCopyOut(bool enabled) {
    final call = _host
        .lookupFunction<Pointer<Uint8> Function(), Pointer<Uint8> Function()>(
          enabled ? 'host_copy_out' : 'host_stop_copy_out',
        );
    _result(call());
  }

  Future<void> _editBroker() async {
    if (_stoppingService) return;
    ++_serviceEpoch;
    _stoppingService = true;
    try {
      final result = await showDialog<BrokerResult>(
        context: context,
        barrierDismissible: false,
        builder: (_) => BrokerSettings(
          port: int.tryParse(_broker?.endpoint?.split(':').last ?? ''),
        ),
      );
      if (mounted && result != null) {
        setState(() {
          _broker = result;
          _scm = _serviceState();
        });
        ScaffoldMessenger.of(
          context,
        ).showSnackBar(const SnackBar(content: Text('已保存常驻服务设置')));
      }
    } finally {
      _stoppingService = false;
      unawaited(_refreshService());
    }
  }

  Future<void> _manageService() async {
    if (active && !_parallel) {
      _error('请先停止普通共享，再管理常驻服务。');
      return;
    }
    _cancelResident();
    final ips = (_readPreferences()['ips'] as List? ?? const [])
        .whereType<String>()
        .where(privateAddress)
        .toSet()
        .toList();
    await showDialog<void>(
      context: context,
      barrierDismissible: false,
      builder: (_) => WindowsServiceDialog(ips: ips),
    );
    await _refreshService();
  }

  Future<void> _editSettings({bool passwordOnly = false}) async {
    final session = sharing;
    final liveIp = _liveCopyIp;
    final current = _readPreferences();
    if (current['error'] != null || current['port'] == null) {
      _error('无法读取共享设置。');
      return;
    }
    final next = await showDialog<Map<String, dynamic>>(
      context: context,
      barrierDismissible: false,
      builder: (_) => ShareSettings(
        passwordOnly: passwordOnly,
        port: current['port'],
        autoPort: current['autoPort'] == true,
        fixed: current['fixed'] == true,
        active: active,
        liveCopyIp: liveIp,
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
        // A temporary-only invitation has no persistent verifier, even if
        // one is saved for later sessions while this invitation is live.
        if (!_parallel) accessInfo?['fixed'] = next['fixed'];
      });
      if (next['startup'] == null || next['fixed'] != true) _cancelResident();
      if (passwordOnly) {
        _syncAccess();
        final stored = next['fixed'] == true;
        _error(
          !stored
              ? '已关闭普通共享永久密码'
              : _parallel && accessInfo?['fixed'] != true
              ? '永久密码已保存，本次邀请的登录方式不变。'
              : '普通共享永久密码已保存',
        );
        return;
      }
      final old = current['startup'];
      final updated = next['startup'];
      final wasOn = old?['copyOut'] == true;
      final nowOn = updated?['copyOut'] == true;
      if (liveIp != null &&
          session == sharing &&
          liveIp == _liveCopyIp &&
          wasOn != nowOn &&
          (nowOn ? updated : old)?['ip'] == liveIp) {
        try {
          _setCopyOut(nowOn);
          setState(() => shareCopies = nowOn);
          _error(nowOn ? '已保存，当前共享已开启自动发送新复制的文本' : '已保存，当前共享已关闭自动发送新复制的文本');
        } catch (_) {
          _error('设置已保存，当前共享未能切换剪贴板权限，请停止共享后重新开启。');
        }
        return;
      }
      _error(active && wasOn != nowOn ? '设置已保存，当前共享不变，下次启动共享时生效。' : '连接设置已保存');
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
      // The host certificate survives restarts. Temporary access does not.
      if (accessInfo?['fingerprint'] != current['fingerprint'] ||
          accessInfo?['shareId'] != current['shareId']) {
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

  Future<void> _showAccess() => showDialog<void>(
    context: context,
    builder: (_) => AccessDialog(
      id: deviceId!,
      initial: accessInfo?['password'] == null ? null : accessInfo,
      issue: _generate,
      status: _relayStatus,
    ),
  );

  Widget _accessButton() => OutlinedButton.icon(
    onPressed: _showAccess,
    icon: const Icon(Icons.key_rounded),
    label: const Text('ID 与密码'),
  );

  bool get supportsSharing => Platform.isMacOS || Platform.isWindows;

  final _vault = CredentialStore.forPlatform();
  Future<bool> _removeCredential(String host) async {
    if (loginTarget(host) != host) return true;
    try {
      await _vault?.remove(host);
      return true;
    } catch (_) {
      if (mounted) _error('未能删除 $host 的系统凭据，请在系统凭据库中检查 DesktopPilot。');
      return false;
    }
  }

  Future<void> _observed() async {
    if (connected &&
        (endpoint.startsWith('pilot+tls://') || relayMatch(endpoint) != null)) {
      final session = _session;
      final removed = recent.remember(endpoint, session: session);
      if (removed != null) unawaited(_removeCredential(removed));
      if (session != null && session.link == endpoint) {
        try {
          await _vault?.save(session);
        } catch (_) {
          if (!mounted) return;
          _error(
            session.remembered
                ? '已连接，但系统未能保存密码。下次启动可能需要重新输入。'
                : '已连接，但未能清除系统保存的密码。请删除设备记录后重试。',
          );
        }
      }
    }
  }

  PasswordSession? _session;
  bool _recoverLogin(Object error) {
    final session = _session;
    if (!mounted ||
        !connected ||
        session == null ||
        session.link != endpoint ||
        error is! StateError ||
        (error.message != 'tls_mismatch' && error.message != 'unauthorized') ||
        ModalRoute.isCurrentOf(context) == false) {
      return false;
    }
    final target = Connections.keyFor(endpoint);
    if (target == null || loginTarget(target) != target) return false;
    recent.expire(endpoint);
    _disconnect();
    address.text = target;
    // Remove the old viewer and its input handlers before prompting.
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted && !connected && address.text == target) {
        _connect(previous: session);
      }
    });
    return true;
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
      final dll = DynamicLibrary.executable();
      if (dll.providesSymbol('pilot_on_service_stop')) {
        _serviceStop = NativeCallable<Void Function()>.listener(_quitClient);
        _serviceStop!.keepIsolateAlive = false;
        dll.lookupFunction<
          Void Function(Pointer<NativeFunction<Void Function()>>),
          void Function(Pointer<NativeFunction<Void Function()>>)
        >('pilot_on_service_stop')(_serviceStop!.nativeFunction);
      }
      _servicePoll = Timer.periodic(
        const Duration(seconds: 20),
        (_) => _refreshService(),
      );
      unawaited(_refreshService());
    }
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted && !connected) checkPilotUpdate(context, automatic: true);
    });
    onFirstFrame = _observed;
    recoverLogin = _recoverLogin;
    _replaceInvite = () {
      if (fullscreen.value) toggleFullscreen();
      setState(() {
        recent.expire(endpoint);
        _session = null;
        connected = false;
        endpoint = '';
        expectedHost = null;
        address.clear();
      });
      fieldFocus.requestFocus();
    };
    if (Platform.isMacOS && Platform.environment['PILOT_SHOW_SHARE'] == '1') {
      WidgetsBinding.instance.addPostFrameCallback((_) => _share());
    } else if (supportsSharing && !connected && !_managed) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (!mounted || connected || active || preferences['fixed'] != true) {
          return;
        }
        final startup = preferences['startup'] as Map<String, dynamic>?;
        if (startup != null) {
          _resident.arm();
          _nativeResident(1);
          _resident.retry(_restoreShare, immediate: true);
        }
      });
    }
  }

  @override
  void dispose() {
    _cancelResident();
    if (Platform.isMacOS) _window.setMethodCallHandler(null);
    ++_serviceEpoch;
    _servicePoll?.cancel();
    if (_serviceStop != null) {
      DynamicLibrary.executable().lookupFunction<
        Void Function(Pointer<NativeFunction<Void Function()>>),
        void Function(Pointer<NativeFunction<Void Function()>>)
      >('pilot_on_service_stop')(nullptr);
      _serviceStop!.close();
    }
    if (_closeListener != null) {
      _onClose(nullptr);
      _closeListener!.close();
    }
    onFirstFrame = null;
    recoverLogin = null;
    _replaceInvite = null;
    sharePoll?.cancel();
    fieldFocus.dispose();
    address.dispose();
    if (sharing != null) _stop();
    super.dispose();
  }

  final _resident = ResidentShare();
  int _nativeResident(int command) {
    if (!Platform.isWindows) return 2;
    final dll = DynamicLibrary.executable();
    if (!dll.providesSymbol('pilot_resident')) return 0;
    return dll.lookupFunction<Int32 Function(Int32), int Function(int)>(
      'pilot_resident',
    )(command);
  }

  void _cancelResident() {
    if (!_resident.armed) return;
    _resident.cancel();
    _nativeResident(2);
  }

  bool _ready(int generation) {
    if (!mounted || !_resident.current(generation)) return false;
    final state = _nativeResident(0);
    if (state == 0) _cancelResident();
    return state == 2;
  }

  Future<bool> _restoreShare(int generation) async {
    if (!_ready(generation) || loadingOptions) return false;
    if (active) return true;
    final cfg = _readPreferences();
    final grant = cfg['startup'] as Map<String, dynamic>?;
    if (grant == null || cfg['fixed'] != true) {
      _cancelResident();
      return false;
    }
    if (!(cfg['ips'] as List).contains(grant['ip'])) return false;
    // The Mac host handles display sleep/wake internally. Do not repeatedly
    // prompt for system permissions or restart a panel stopped by the user.
    if (Platform.isMacOS) _cancelResident();
    await _share(startup: grant, generation: generation);
    return active;
  }

  void _stop({bool manual = true}) {
    if (manual) _cancelResident();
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

  bool _desktopPaused = false;

  void _clearSharing() {
    _parallel = false;
    _desktopPaused = false;
    sharePoll?.cancel();
    sharePoll = null;
    accessInfo = null;
    sharing = null;
    shareScope = ShareScope.window;
    monitorLabel = '';
    shareWrite = false;
    shareAudio = false;
    shareClipboard = false;
    shareCopies = false;
    _liveCopyIp = null;
  }

  void _watchSharing() {
    final query = _host.lookupFunction<Int32 Function(), int Function()>(
      'host_active',
    );
    sharePoll = Timer.periodic(const Duration(milliseconds: 500), (_) {
      if (!mounted) return;
      final state = query();
      if (state != 0) {
        if (_desktopPaused != (state == 2)) {
          setState(() => _desktopPaused = state == 2);
        }
        _syncAccess();
        return;
      }
      setState(_clearSharing);
      final panel = sharePanel;
      if (panel != null && panel.isActive) {
        panel.navigator?.removeRoute(panel);
      }
      if (_resident.armed && _nativeResident(0) != 0) {
        _error('共享暂停，等待桌面恢复。可在托盘中停止自动恢复。');
        _resident.retry(_restoreShare);
      } else {
        _cancelResident();
        _error('共享已停止，邀请链接已失效。');
      }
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

  Future<void> _share({
    Map<String, dynamic>? startup,
    int? generation,
    bool byId = false,
  }) async {
    final automatic = startup != null;
    if (Platform.isWindows &&
        automatic &&
        (_scm != 0 || _serviceState() != 0)) {
      _cancelResident();

      return;
    }
    try {
      preferences = _readPreferences();
      if (!automatic && !active && !loadingOptions) _cancelResident();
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
                Int32 Function(Uint32, Int32, Int32, Int32),
                int Function(int, int, int, int)
              >('pilot_start_primary');
          if (start(
                _bind(requested!),
                startup['control'] == true ? 1 : 0,
                startup['copyOut'] == true ? 1 : 0,
                startup['lockControl'] == true ? 1 : 0,
              ) !=
              1) {
            _error('自动共享失败，请检查录屏和控制权限、主显示器及端口。');
            return;
          }
          setState(() {
            macSharing = true;
            preferences = _readPreferences();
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
              preferences = _readPreferences();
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
        if (automatic) {
          if (generation == null || !_ready(generation)) return;
          final latest = _readPreferences();
          if (latest['fixed'] != true ||
              jsonEncode(latest['startup']) != jsonEncode(startup)) {
            return;
          }
        }
        final (choices, ips, monitors) = options;
        if (choices.isEmpty && monitors.isEmpty) {
          if (automatic) return;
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
        if (automatic && (monitor < 0 || !ips.contains(requested) || active)) {
          // Retry when the approved interface and primary screen return.
          return;
        }
        if (monitor < 0) monitor = 0;
        final preferDesktop =
            monitors.isNotEmpty && (ips.isNotEmpty || choices.isEmpty);
        String? ip = preferDesktop ? ips.firstOrNull : null;
        int xid = choices.isEmpty ? 0 : choices.first['xid'];
        var scope = preferDesktop ? ShareScope.desktop : ShareScope.window;
        bool write = false;
        bool ai = false;
        bool audio = false;
        bool clipboard = false;
        bool copyOut = false;
        bool relay = false;
        bool fixed = false;
        if (automatic) {
          ip = requested;
          scope = ShareScope.desktop;
          write = startup['control'] == true;
          copyOut = write && startup['copyOut'] == true;
        }
        final invitationOnly =
            Platform.isWindows && !automatic && _serviceState() != 0;
        if (!automatic) {
          if (byId && ips.isEmpty) {
            _error('未找到可用于 ID 共享的局域网地址。');
            return;
          }
          final selection = await showDialog<ShareSelection>(
            context: context,
            builder: (_) => ShareSetupDialog(
              monitors: [for (var i = 0; i < monitors.length; i++) label(i)],
              choices: choices,
              ips: ips,
              monitor: monitor,
              scope: scope,
              ip: ip,
              xid: xid,
              invitationOnly: invitationOnly,
              startWithRelay: byId,
              preferences: () => preferences,
              editSettings: () => _editSettings(passwordOnly: invitationOnly),
              stopHint: stopHint,
            ),
          );
          if (selection == null || !mounted) return;
          (
            :scope,
            :ip,
            :xid,
            :monitor,
            :write,
            :ai,
            :audio,
            :clipboard,
            :copyOut,
            :relay,
            :fixed,
          ) = selection;
        }
        final entire = scope == ShareScope.desktop;
        ai = ai && !entire && ip != null;
        final aiDesktop = ai && scope == ShareScope.windows;
        write = write && (!entire || ip != null);
        if (ai) {
          final title = choices.firstWhere((w) => w['xid'] == xid)['title'];
          final target = aiDesktop
              ? '桌面可见窗口（含新窗口）。AI 可跨应用查看窗口标题，请先关闭私人窗口。'
              : '窗口 #$xid  $title';
          final confirmed = await showDialog<bool>(
            context: context,
            builder: (ctx) => AlertDialog(
              title: Text(write ? '允许 AI 操作窗口？' : '共享给 AI 查看？'),
              scrollable: true,
              content: SizedBox(
                width: 400,
                child: Text(
                  '$target\n\nAI 将获取画面、控件名称、类型、状态和位置。画面与标签可能含敏感信息。'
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
                  '${label(monitor)}\n获得邀请链接的人可以操作鼠标和键盘、打开文件或修改系统设置。密码登录的 AI 也可读取控件、填表和点击。仅向可信设备提供密码或邀请。'
                  '${copyOut ? '\n\n新复制的文本将自动发送到控制端，可能包含密码和验证码。' : ''}'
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
        if (!mounted) return;
        if ((_serviceState() != 0) != invitationOnly) {
          await _refreshService();
          if (mounted) _error('常驻服务状态已变化，请重新选择共享范围。');
          return;
        }
        final bind = ip == null ? 0 : _bind(ip);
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
              >(
                aiDesktop
                    ? 'host_start_ai_desktop'
                    : ai
                    ? 'host_start_ai'
                    : 'host_start',
              );
          result = start(
            xid,
            ai ? bind : (scope == ShareScope.windows ? 1 : 0),
            write ? 1 : 0,
          );
        }
        var uri = _result(result)['uri'] as String;
        if (ip != null && !ai) {
          try {
            if (invitationOnly) {
              final invite = _host
                  .lookupFunction<
                    Pointer<Uint8> Function(Uint32, Uint32),
                    Pointer<Uint8> Function(int, int)
                  >(fixed ? 'host_invite_fixed' : 'host_invite');
              final preferDefault =
                  _listening && !_broker!.endpoint!.endsWith(':21118');
              uri =
                  _result(invite(bind, preferDefault ? 1 : 0))['uri'] as String;
            } else {
              final direct = _host
                  .lookupFunction<
                    Pointer<Uint8> Function(Uint32),
                    Pointer<Uint8> Function(int)
                  >('host_direct');
              try {
                uri = _result(direct(bind))['uri'] as String;
              } on StateError catch (error) {
                if (automatic ||
                    preferences['autoPort'] != false ||
                    !{'port_in_use', 'port_denied'}.contains(error.message) ||
                    !mounted) {
                  rethrow;
                }
                final port = preferences['port'] as int;
                final retry = await showDialog<bool>(
                  context: context,
                  builder: (ctx) => AlertDialog(
                    title: Text('端口 $port 无法使用'),
                    content: Text(shareFailure(error, port)),
                    actions: [
                      TextButton(
                        onPressed: () => Navigator.pop(ctx, false),
                        child: const Text('取消'),
                      ),
                      FilledButton(
                        onPressed: () => Navigator.pop(ctx, true),
                        child: const Text('改为自动并重试'),
                      ),
                    ],
                  ),
                );
                if (!mounted || retry != true) {
                  _stop();
                  return;
                }
                preferences = await saveShareSettings({
                  'port': port,
                  'autoPort': true,
                });
                if (!mounted) {
                  _stop();
                  return;
                }
                uri = _result(direct(bind))['uri'] as String;
              }
              preferences = _readPreferences();
            }
            if (entire && write && copyOut) {
              _setCopyOut(true);
            }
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
            _stop(manual: !automatic);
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
          _parallel = invitationOnly;
          sharing = uri;
          shareScope = scope;
          monitorLabel = entire ? label(monitor) : '';
          shareWrite = write;
          shareAudio = audio && entire && ip != null;
          shareCopies = copyOut && write && entire && ip != null;
          _liveCopyIp = entire && write && monitors[monitor]['primary'] == true
              ? ip
              : null;
          shareClipboard = clipboard && write && entire && ip != null;
        });
        if (invitationOnly && relay && !ai && ip != null) {
          try {
            _generate(int.parse(deviceId!));
          } catch (_) {
            setState(_stop);
            _error('未能开启 ID 共享，已关闭本次邀请。');
            return;
          }
          await _showAccess();
          return;
        }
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
          title: PilotTitle(
            Icons.screen_share_outlined,
            '正在共享 · ${shareScope.label}',
          ),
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
                      ? '局域网直连 · $shareMode    ${lan!.authority}'
                      : '仅本机或手动转发 · $shareMode',
                ),
                if (desktopActive) Text(monitorLabel),
                if (desktopActive || aiActive) ...[
                  const SizedBox(height: 12),
                  const Text(
                    stopHint,
                    style: TextStyle(color: PilotColors.blue),
                  ),
                ],
                const SizedBox(height: 12),
                Text(
                  _parallel ? '仅发给可信设备。结束邀请不会中断常驻服务。' : '仅发给可信设备。停止共享后链接失效。',
                ),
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
                      color: PilotColors.blue,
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
              style: FilledButton.styleFrom(
                backgroundColor: PilotColors.danger,
              ),
              onPressed: () {
                setState(_stop);
                Navigator.pop(ctx);
              },
              child: Text(_parallel ? '结束本次邀请' : '停止共享'),
            ),
          ],
        ),
      );
      sharePanel = panel;
      await Navigator.of(context, rootNavigator: true).push(panel);
      if (sharePanel == panel) sharePanel = null;
    } catch (error) {
      if (automatic && Platform.isWindows && _resident.armed) {
        if (error is StateError &&
            const {
              'display_changed',
              'desktop_unavailable',
              'invalid_bind',
              'capture_failed',
              'bind_failed',
              'port_in_use',
            }.contains(error.message)) {
          return;
        }
        _cancelResident();
      }
      if (mounted) {
        await showDialog<void>(
          context: context,
          builder: (ctx) => AlertDialog(
            title: const Text('无法共享'),
            content: Text(
              shareFailure(error, preferences['port'] ?? defaultDirectPort),
            ),
            actions: [
              TextButton(
                onPressed: () => Navigator.pop(ctx),
                child: const Text('知道了'),
              ),
            ],
          ),
        );
      }
    }
  }

  Future<void> _connect({String? invitation, PasswordSession? previous}) async {
    PasswordSession? session = previous;
    var value = invitation ?? address.text.trim();
    final target = loginTarget(value);
    if (expectedHost != null &&
        invitation == null &&
        (target ?? Connections.keyFor(value)) != expectedHost) {
      _error('邀请地址和所选设备不一致。请确认设备或取消选择。');
      return;
    }
    if (target != null) {
      if (target == deviceId) {
        _error('请输入对方的设备 ID。');
        return;
      }
      session = await showDialog<PasswordSession>(
        barrierDismissible: false,
        context: context,
        builder: (_) => LoginDialog(
          target,
          store: _vault,
          onRejected: () {
            final old = recent.session(target);
            if (old != null) setState(() => recent.expire(old.link));
          },
          previous: previous ?? recent.session(target),
        ),
      );
      if (!mounted || session == null) return;
      value = session.link;
    }
    if (!validEndpoint(value)) {
      _error('请输入 9 位设备 ID、局域网 IP 或完整邀请链接。');
      return;
    }
    setState(() {
      _session = session;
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
          : _managed
          ? '发起临时邀请'
          : '共享本机',
    ),
  );

  Widget _home() {
    return ConnectionHome(
      machine: Platform.localHostname,
      active: _managed ? _listening : active,
      serviceManaged: _managed,
      editPassword: supportsSharing
          ? () => _editSettings(passwordOnly: true)
          : null,
      hasPassword: supportsSharing && preferences['fixed'] == true,
      deviceId: deviceId,
      address: address,
      fieldFocus: fieldFocus,
      expectedHost: expectedHost,
      onDeselect: () => setState(() => expectedHost = null),
      onConnect: () => _connect(),
      hosts: recent.hosts,
      contacts: recent.contacts,
      canResume: (host) => recent.invite(host) != null,
      onRemove: (host) async {
        if (!await _removeCredential(host) || !mounted) return;
        setState(() {
          if (!recent.forget(host)) {
            _error('无法更新本地通讯录，请检查目录写入权限。');
          }
          if (expectedHost == host) expectedHost = null;
        });
      },
      onSelect: (host) {
        final previous = recent.invite(host);
        if (previous != null) {
          _connect(invitation: previous, previous: recent.session(host));
          return;
        }
        if (!host.contains(':') && !isDeviceId(host)) {
          // Older builds lost the port. Let the user confirm or replace it
          // before attempting to contact a potentially different service.
          setState(() => expectedHost = null);
          address.value = TextEditingValue(
            text: '$host:$defaultDirectPort',
            selection: TextSelection(
              baseOffset: host.length + 1,
              extentOffset: host.length + 1 + '$defaultDirectPort'.length,
            ),
          );
          fieldFocus.requestFocus();
          _error('旧记录没有保存端口，请确认或修改端口后连接。');
          return;
        }
        if (isDeviceId(host)) {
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
      sharing: _managed
          ? Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                if (!active)
                  SwitchListTile(
                    contentPadding: EdgeInsets.zero,
                    title: const Text('允许 ID 中继'),
                    subtitle: const Text('可使用普通共享永久密码或一次性密码'),
                    value: false,
                    onChanged: loadingOptions
                        ? null
                        : (_) => _share(byId: true),
                  )
                else ...[
                  if (_desktopPaused)
                    const Text('邀请画面和控制已暂停', style: pilotNote),
                  if (sharing!.startsWith('pilot+tls://')) ...[
                    HostAccess(
                      address: Uri.parse(sharing!).authority,
                      active: true,
                      info: accessInfo,
                      fixed: accessInfo?['fixed'] == true,
                      relay: relayState,
                      issue: _refreshPassword,
                      edit: _editSettings,
                      invitationOnly: true,
                    ),
                  ] else
                    Text(
                      aiActive ? 'AI 专用邀请不使用本机 ID' : '仅本机邀请不使用本机 ID',
                      style: pilotNote,
                    ),
                  if (desktopActive || aiActive)
                    const Text(stopHint, style: pilotNote),
                ],
                _shareButton(),
                if (active)
                  TextButton.icon(
                    onPressed: () => setState(_stop),
                    icon: const Icon(Icons.link_off),
                    label: const Text('结束本次邀请'),
                  ),
                const Divider(),
                const Text(
                  '常驻服务',
                  style: TextStyle(fontWeight: FontWeight.w600),
                ),
                HostAccess(
                  address: _listening ? _broker!.endpoint! : '',
                  fixed: _listening,
                  active: _listening,
                  info: null,
                  relay: 0,
                  edit: _editBroker,
                  service: _manageService,
                  issue: (_) => _manageService(),
                  managed: true,
                  servicePin: _broker?.pin,
                  serviceStatus: _scm == 1
                      ? '常驻服务已停用'
                      : _scm == 3
                      ? '服务状态变化中'
                      : !_listening
                      ? '尚未确认服务监听地址'
                      : switch (_broker?.desktop) {
                          'running' =>
                            _broker?.system == true
                                ? '系统模式 · 桌面进程运行中'
                                : '桌面进程运行中',
                          'missing' => '桌面进程未运行',
                          'starting' => '正在等待桌面进程',
                          _ => '请检查桌面进程状态',
                        },
                ),
                if (_scm == 2)
                  TextButton.icon(
                    onPressed: _stopService,
                    icon: const Icon(Icons.stop_screen_share_outlined),
                    label: const Text('停用常驻服务'),
                  ),
              ],
            )
          : supportsSharing
          ? Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                if (_desktopPaused)
                  const Text('桌面暂不可用，已暂停画面和控制。原显示器恢复后可重新连接。', style: pilotNote),
                HostAccess(
                  address: previewAddress,
                  active: active,
                  info: accessInfo,
                  fixed: accessInfo?['fixed'] ?? preferences['fixed'] == true,
                  relay: relayState,
                  edit: _editSettings,
                  service: Platform.isWindows ? _manageService : null,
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
                      style: TextStyle(fontSize: 12, color: PilotColors.muted),
                    ),
                  TextButton.icon(
                    style: TextButton.styleFrom(
                      foregroundColor: PilotColors.danger,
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
    if (!connected) {
      return Scaffold(
        body: _home(),
        floatingActionButton: Platform.isMacOS || Platform.isWindows
            ? const LocalAssistantButton()
            : null,
      );
    }
    return Scaffold(
      backgroundColor: PilotColors.soft,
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
                            color: PilotColors.blue,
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
                            tooltip: _managed
                                ? (active ? '管理临时邀请' : '发起临时邀请')
                                : macSharing
                                ? '正在共享 · 管理'
                                : active
                                ? '管理共享 · $shareMode'
                                : '共享本机',
                            onPressed: loadingOptions ? null : _share,
                            icon: Icon(
                              active
                                  ? Icons.sensors
                                  : Icons.screen_share_outlined,
                              color: active ? PilotColors.blue : null,
                            ),
                          ),
                        ],
                        if (narrow)
                          IconButton(
                            tooltip: '断开查看',
                            onPressed: _disconnect,
                            icon: const Icon(
                              Icons.link_off,
                              color: PilotColors.danger,
                            ),
                          )
                        else
                          TextButton.icon(
                            style: TextButton.styleFrom(
                              foregroundColor: PilotColors.danger,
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
      _session = null;
      endpoint = '';
    });
  }
}

void setDragSurface(int texture, Rect bounds) {
  if (!Platform.isWindows) return;
  final lib = DynamicLibrary.executable();
  if (!lib.providesSymbol('pilot_drag_surface')) return;
  lib.lookupFunction<
    Void Function(Int64, Int32, Int32, Int32, Int32),
    void Function(int, int, int, int, int)
  >('pilot_drag_surface')(
    texture,
    bounds.left.round(),
    bounds.top.round(),
    bounds.right.round() - bounds.left.round(),
    bounds.bottom.round() - bounds.top.round(),
  );
}

final bool dragPreviewEnabled = Platform.environment['PILOT_PREDICT'] == '1';

final bool nativeMotionEnabled =
    Platform.isWindows && Platform.environment['PILOT_MOTION_SURFACE'] != '0';

void setMotionSurface(int texture, Rect bounds, Offset? source) {
  if (!Platform.isWindows) return;
  final lib = DynamicLibrary.executable();
  if (!lib.providesSymbol('pilot_motion_surface')) return;
  lib.lookupFunction<
    Void Function(Int64, Int32, Int32, Int32, Int32, Int32, Int32),
    void Function(int, int, int, int, int, int, int)
  >('pilot_motion_surface')(
    texture,
    bounds.left.round(),
    bounds.top.round(),
    bounds.right.round() - bounds.left.round(),
    bounds.bottom.round() - bounds.top.round(),
    source?.dx.round() ?? -1,
    source?.dy.round() ?? -1,
  );
}
