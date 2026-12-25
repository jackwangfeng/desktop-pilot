import 'dart:async';
import 'dart:convert';
import 'dart:math' as math;
import 'dart:ui' as ui;

import 'package:flutter/foundation.dart' show defaultTargetPlatform, kIsWeb;
import 'package:flutter/gestures.dart';
import 'package:flutter/material.dart';
import 'pilot_theme.dart';
import 'package:flutter/services.dart';

import 'pilot_logo.dart';
import 'display_modes.dart';
import 'resolution_menu.dart';
import 'client.dart';
import 'pilot_about.dart';
import 'session_stats.dart';
import 'remote_input.dart';
import 'drag_preview.dart';
import 'motion_surface.dart';
import 'shell_native.dart' if (dart.library.js_interop) 'shell_web.dart';

const accent = PilotColors.blue;
const muted = PilotColors.muted;
const panel = Colors.white;
const rail = PilotColors.soft;
const border = PilotColors.line;

bool validClipText(String text) =>
    text.isNotEmpty &&
    text.length <= 1048576 &&
    !text.contains('\u0000') &&
    utf8.encode(text).length <= 1048576;

void main() {
  registerViewerFontLicense();
  runApp(const MainApp());
}

class MainApp extends StatelessWidget {
  const MainApp({super.key});

  @override
  Widget build(BuildContext context) => MaterialApp(
    title: 'DesktopPilot · 实时窗口',
    debugShowCheckedModeBanner: false,
    theme: pilotTheme,
    home: desktopShell(const PilotViewer()),
  );
}

enum _Link { connecting, live, reconnecting, paused }

class PilotViewer extends StatefulWidget {
  const PilotViewer({
    super.key,
    this.initiallyPaused = false,
    this.createClient,
  });
  final PilotClient Function()? createClient;
  final bool initiallyPaused;

  @override
  State<PilotViewer> createState() => _PilotViewerState();
}

class _PilotViewerState extends State<PilotViewer> with WidgetsBindingObserver {
  PilotClient? client;
  final _clock = Stopwatch()..start();
  SessionStats _stats = SessionStats();
  int? _queuedAt;
  int _imageVersion = 0;
  int _motionUntil = 0;
  int _dragUntil = 0;
  int _nextHud = 0;
  final _preview = DragPreview();
  final _viewport = GlobalKey();
  final _nativeMotion = MotionSurface(setMotionSurface);
  bool _visibleRoute = false;
  int _noticeUntil = 0;

  void _presentMotion(PilotFrame fresh, int now) {
    if (!nativeMotionEnabled) return;
    final texture = fresh.textureId;
    final view = _viewport.currentContext;
    if (!_visibleRoute ||
        view == null ||
        texture == null ||
        !fresh.desktop ||
        link != _Link.live ||
        _dragSurface ||
        input.dragging ||
        now < _noticeUntil ||
        WidgetsBinding.instance.lifecycleState != AppLifecycleState.resumed) {
      _nativeMotion.clear();
      return;
    }
    if (fresh.kind == 'same') return;
    final box = view.findRenderObject();
    if (box is! RenderBox ||
        !box.attached ||
        !box.hasSize ||
        box.size.isEmpty) {
      _nativeMotion.clear();
      return;
    }
    final dpr = View.of(view).devicePixelRatio;
    final local = _Pixels(fresh, zoom, pan, dpr).destination(box.size);
    final visible = local.intersect(Offset.zero & box.size);
    if (visible.isEmpty || zoom > 1) {
      _nativeMotion.clear();
      return;
    }
    final dst = visible.shift(box.localToGlobal(Offset.zero));
    _nativeMotion.update(
      now,
      texture,
      Rect.fromLTRB(
        dst.left * dpr,
        dst.top * dpr,
        dst.right * dpr,
        dst.bottom * dpr,
      ),
      zoom == 1 ? (visible.topLeft - local.topLeft) * dpr : null,
    );
  }

  bool _dragSurface = false;
  Timer? _settle;

  void _hideDrag() {
    _preview.clear();
    _settle?.cancel();
    _settle = null;
    if (!_dragSurface) return;
    _dragSurface = false;
    setDragSurface(-1, Rect.zero);
  }

  void _endDrag() {
    _preview.clear();
    if (!_dragSurface || input.dragging) return;
    // Keep the last few remote updates on the fast path while Flutter catches up.
    _settle = Timer(const Duration(milliseconds: 140), _hideDrag);
  }

  void _resetStats() {
    _nativeMotion.clear();
    _noticeUntil = 0;
    _stats = SessionStats();
    _clock.reset();
    _motionUntil = 0;
    _dragUntil = 0;
    _queuedAt = null;
  }

  late final input = RemoteInput(wake: _wake, readPaste: _readPaste);

  bool get _largeClipboard => frame?.clipboardMaxBytes == 1048576;
  String get _clipLimitNotice => _largeClipboard
      ? '仅支持 1 MiB 以内的非空纯文本。'
      : '旧版共享端仅支持 2 KiB 以内的纯文本，请分段发送或升级共享端。';
  bool _canSendText(String text) =>
      validClipText(text) &&
      (_largeClipboard ||
          (utf8.encode(text).length <= 2048 &&
              utf8.encode(jsonEncode(text)).length <= 3400));

  Future<String?> _readPaste() async {
    final epoch = _clipEpoch;
    bool ready() =>
        mounted &&
        epoch == _clipEpoch &&
        !_inactive &&
        keys.hasFocus &&
        link == _Link.live &&
        input.full &&
        frame?.control == true &&
        frame?.pasteText == true;
    if (!ready()) return null;
    try {
      final text = (await Clipboard.getData(Clipboard.kTextPlain))?.text;
      if (!ready()) return null;
      if (text == null || !_canSendText(text)) {
        _notice(_clipLimitNotice);
        return null;
      }
      return text;
    } catch (_) {
      if (ready()) _notice('无法读取本机剪贴板，请检查权限。');
      return null;
    }
  }

  final keys = FocusNode();
  bool rejected = false;
  bool listening = false;
  late final AppLifecycleListener lifecycle;
  // Keep the viewer's choice separate from the current ability to send input.
  // A fresh, authorized frame is still required after every interruption.
  bool _controlWanted = true;
  bool _inactive = false;
  bool _receiveCopies = true;
  bool get _canReceive =>
      !kIsWeb &&
      (defaultTargetPlatform == TargetPlatform.windows ||
          defaultTargetPlatform == TargetPlatform.macOS ||
          defaultTargetPlatform == TargetPlatform.linux) &&
      link == _Link.live &&
      frame?.copyOut == true &&
      frame?.desktop == true &&
      frame?.control == true;
  Future<void> _acceptCopy(String text) async {
    if (!validClipText(text)) return;
    try {
      await Clipboard.setData(ClipboardData(text: text));
    } catch (_) {
      if (mounted) _notice('写入本机剪贴板失败，请重新复制。');
    }
  }

  PilotFrame? frame;
  Timer? timer;
  late _Link link;
  int backoff = 250;
  int zoom = 0;
  Offset pan = Offset.zero;
  bool busy = false;
  String? problem;
  bool _waitingDesktop = false;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    fullscreen.addListener(_clearSurfaces);
    final state = WidgetsBinding.instance.lifecycleState;
    _inactive = state != null && state != AppLifecycleState.resumed;
    lifecycle = AppLifecycleListener(
      onInactive: () {
        _inactive = true;
        _nativeMotion.clear();
        if (mounted && input.enabled) {
          setState(() => _disarm(release: true));
          setRemoteKeyboard(false);
        }
      },
      onResume: () {
        _inactive = false;
        if (mounted && _controlWanted && link == _Link.live) _wake();
      },
    );
    link = widget.initiallyPaused ? _Link.paused : _Link.connecting;
    if (link != _Link.paused) timer = Timer(Duration.zero, _poll);
  }

  void _clearSurfaces() {
    _nativeMotion.clear();
    _hideDrag();
  }

  @override
  void didChangeMetrics() => _clearSurfaces();

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    fullscreen.removeListener(_clearSurfaces);
    timer?.cancel();
    lifecycle.dispose();
    _nativeMotion.clear();
    _disarm();
    setRemoteKeyboard(false);
    _preview.dispose();
    keys.dispose();
    client?.close();
    frame?.dispose();
    super.dispose();
  }

  int _quality = 0;
  int _appliedQuality = 0;
  PilotEvent? _resolution;

  void _setMode(Resolution? size) {
    final info = frame?.displayModes;
    if (link != _Link.live ||
        !input.full ||
        frame?.control != true ||
        info == null ||
        (size != null && !info.modes.contains(size))) {
      return;
    }
    _resolution = {
      'kind': 'resolution',
      if (size == null)
        'restore': true
      else ...{
        'width': size.$1,
        'height': size.$2,
      },
    };
    keys.requestFocus();
    _wake();
  }

  void _setQuality(int value) {
    if (link != _Link.live || frame?.displayModes == null) return;
    setState(() => _quality = value);
    if (input.enabled) keys.requestFocus();
    _wake();
  }

  int _clipEpoch = 0;
  PilotEvent? _clipRequest;
  String? _received;
  Timer? _expireClip;
  bool _sending = false;

  bool get _canClip =>
      mounted &&
      link == _Link.live &&
      input.full &&
      frame?.control == true &&
      frame?.clipboard == true;

  void _forgetClip() {
    _clipEpoch++;
    _clipRequest = null;
    _sending = false;
    _expireClip?.cancel();
    _received = null;
  }

  void _disarm({bool release = false}) {
    // Drop queued actions even when the viewer intends to resume control.
    _hideDrag();
    _dragUntil = 0;
    _resolution = null;
    _forgetClip();
    _queuedAt = null;
    input.disarm(release: release);
    _stats.drag(false, _clock.elapsedMilliseconds);
  }

  void _notice(String text, {int seconds = 2}) {
    if (!mounted) return;
    _nativeMotion.clear();
    _noticeUntil = _clock.elapsedMilliseconds + seconds * 1000 + 500;
    ScaffoldMessenger.of(context)
      ..hideCurrentSnackBar()
      ..showSnackBar(
        SnackBar(
          behavior: SnackBarBehavior.floating,
          margin: const EdgeInsets.fromLTRB(12, 0, 12, 54),
          content: Text(text),
          duration: Duration(seconds: seconds),
        ),
      );
  }

  Future<void> _requestClipboard(bool send, int epoch) async {
    if (!_canClip || epoch != _clipEpoch || _sending) return;
    setState(() => _sending = true);
    try {
      final PilotEvent event = {'kind': send ? 'clipWrite' : 'clipRead'};
      if (send) {
        final text = (await Clipboard.getData(Clipboard.kTextPlain))?.text;
        if (!_canClip || epoch != _clipEpoch) return;
        if (text == null || !_canSendText(text)) {
          setState(_forgetClip);
          _notice(_clipLimitNotice);
          return;
        }
        event['text'] = text;
      }
      _clipRequest = event;
      _wake();
    } catch (_) {
      if (!mounted || epoch != _clipEpoch) return;
      setState(_forgetClip);
      _notice('无法读取本机剪贴板，请检查权限。');
    }
  }

  void _clipResult(PilotEvent request, PilotFrame reply) {
    setState(_forgetClip);
    if (reply.inputOk != true) {
      _notice('剪贴板传输失败，请检查内容和授权。');
    } else if (request['kind'] == 'clipWrite') {
      _notice('已发送至远端剪贴板');
    } else if (reply.clipText != null && validClipText(reply.clipText!)) {
      _received = reply.clipText;
      _expireClip = Timer(const Duration(seconds: 20), () {
        if (mounted) setState(_forgetClip);
      });
      _notice('已接收文本。点底栏复制按钮写入本机剪贴板。');
    } else {
      _notice('远端没有可接收的纯文本。');
    }
  }

  Future<void> _copyReceived() async {
    final text = _received;
    if (!_canClip || text == null) return;
    setState(_forgetClip);
    try {
      await Clipboard.setData(ClipboardData(text: text));
      _notice('已复制到本机剪贴板');
    } catch (_) {
      _notice('无法写入本机剪贴板，请检查权限。');
    }
  }

  Widget _clipboardButton() {
    final epoch = _clipEpoch;
    if (_received != null) {
      return IconButton(
        tooltip: '复制到本机剪贴板',
        icon: const Icon(Icons.copy_rounded, color: accent, size: 20),
        onPressed: _copyReceived,
      );
    }
    return PopupMenuButton<bool>(
      tooltip: '传输剪贴板文本',
      enabled: !_sending,
      icon: Icon(
        _sending ? Icons.hourglass_top : Icons.content_paste_rounded,
        color: muted,
        size: 20,
      ),
      onSelected: (send) => _requestClipboard(send, epoch),
      itemBuilder: (_) => const [
        PopupMenuItem(value: true, child: Text('发送本机文本到远端剪贴板')),
        PopupMenuItem(value: false, child: Text('获取远端剪贴板文本')),
      ],
    );
  }

  bool _sendingInput = false;
  bool _frameBarrier = false;
  bool _flushScheduled = false;

  // The frame receiver may be waiting on capture, PNG transfer or GPU upload.
  // Coalesce a burst of motion but never wait for that receiver to finish.
  void _scheduleInput() {
    if (!mounted ||
        _flushScheduled ||
        _sendingInput ||
        _frameBarrier ||
        !input.pending ||
        input.pastePending ||
        client?.independentInput != true) {
      return;
    }
    _flushScheduled = true;
    scheduleMicrotask(_sendInput);
  }

  Future<void> _sendInput() async {
    _flushScheduled = false;
    final connection = client;
    final shown = frame;
    if (!mounted ||
        _sendingInput ||
        _frameBarrier ||
        connection == null ||
        !connection.independentInput ||
        shown == null ||
        !shown.control ||
        !shown.desktop ||
        !shown.instant ||
        input.pastePending ||
        !input.pending) {
      return;
    }
    final batch = input.drain();
    if (batch.isEmpty) return;
    // A held stationary button emits only a watchdog heartbeat. Don't run
    // the burst cadence indefinitely when the pointer isn't moving.
    if (batch.any((e) => e['kind'] == 'dragMove' || e['kind'] == 'up')) {
      _dragUntil = _clock.elapsedMilliseconds + 120;
    }
    final stats = _stats;
    final now = _clock.elapsedMilliseconds;
    final queued = _queuedAt ?? now;
    _queuedAt = input.pending ? now : null;
    _sendingInput = true;
    try {
      await connection.sendInput(shown.seq, batch);
      if (mounted && stats == _stats) {
        stats.directAck(_clock.elapsedMilliseconds - queued);
      }
    } catch (error) {
      // A lost confirmation might mean the click was already applied.
      if (mounted && stats == _stats) {
        final reason = error is StateError ? error.message : '';
        final stale = reason == 'expired_frame';
        setState(() {
          if (!stale) _controlWanted = false;
          _disarm();
          rejected = !stale;
        });
        _notice(switch (reason) {
          'expired_frame' => '画面已更新，已丢弃这次操作。',
          'input_busy' => '已有键鼠连接在使用，请稍后重新启用控制。',
          'read_only' => '当前连接没有控制权，请检查共享端授权和其他查看器。',
          'input_blocked' => '远端未能完成输入，请检查桌面是否已解锁、窗口是否需要管理员权限。',
          _ => '未收到远端输入确认，已暂停控制。请确认远端状态后重新启用。',
        });
      }
    } finally {
      _sendingInput = false;
      _scheduleInput();
    }
  }

  void _wake() {
    _stats.drag(input.dragging, _clock.elapsedMilliseconds);
    if (input.pending) {
      _queuedAt ??= _clock.elapsedMilliseconds;
      _scheduleInput();
    }
    if (mounted && !busy && link == _Link.live) {
      timer?.cancel();
      timer = Timer(Duration.zero, _poll);
    }
  }

  Future<void> _poll() async {
    // Pausing discards all queued input except a previously sent button's up.
    if (!mounted || busy || (link == _Link.paused && !input.pending)) return;
    busy = true;
    final watch = Stopwatch()..start();
    int delay = 0;
    try {
      final connection = client ??=
          widget.createClient?.call() ?? PilotClient();
      final independent =
          (connection.independentInput && !input.pastePending) || _sendingInput;
      if (independent) _scheduleInput();
      if (link == _Link.paused && independent) return;
      final buffered = connection.prefetched;
      final batch = independent || buffered
          ? const <PilotEvent>[]
          : input.drain();
      final queued = _queuedAt;
      if (!independent && !buffered) {
        _queuedAt = input.pending ? _clock.elapsedMilliseconds : null;
      }
      final ready =
          !buffered && batch.isEmpty && !_sendingInput && !input.pending;
      final stats = _stats;
      final epoch = _clipEpoch;
      final request = ready && _canClip ? _clipRequest : null;
      if (request != null) _clipRequest = null;
      final info = frame?.displayModes;
      final mode = ready && request == null && input.full && info != null
          ? _resolution
          : null;
      if (mode != null) _resolution = null;
      final nextQuality = info == null || link != _Link.live
          ? 0
          : ready && request == null && mode == null
          ? _quality
          : _appliedQuality;
      final changingQuality = nextQuality != _appliedQuality;
      connection.quality = nextQuality;
      _appliedQuality = nextQuality;
      final following = _receiveCopies && _canReceive;
      connection.followCopies = following;
      // State-changing requests stay on the ordered frame stream. Do not
      // let new pointer coordinates cross a pending display change.
      _frameBarrier =
          batch.isNotEmpty ||
          request != null ||
          mode != null ||
          changingQuality;
      // A software snapshot also has an asynchronous upload. Let one
      // verified desktop request overlap it, including in read-only mode.
      connection.allowPrefetch =
          link == _Link.live &&
          frame?.desktop == true &&
          !_frameBarrier &&
          _clipRequest == null &&
          _resolution == null &&
          _quality == _appliedQuality &&
          (independent || !input.enabled);
      final fresh = await connection.next(
        input: mode != null
            ? [mode]
            : request == null
            ? batch
            : [request],
      );
      if (!mounted || link == _Link.paused) {
        fresh.dispose();
        return;
      }
      if (stats == _stats) {
        stats.frame(_clock.elapsedMilliseconds, fresh.bytes, fresh.ms.round());
        if (connection.stages case (final receive, final decode)) {
          stats.pipeline(receive, decode, (fresh.ms * 1000).round());
        }
        if (fresh.kind != 'same') {
          final version = ++_imageVersion;
          if (input.dragging && fresh.textureId != null) {
            stats.changedImage(_clock.elapsedMilliseconds);
          } else if (input.dragging) {
            WidgetsBinding.instance.addPostFrameCallback((_) {
              if (mounted && stats == _stats && version == _imageVersion) {
                stats.changedImage(_clock.elapsedMilliseconds);
              }
            });
          }
        }
        if (queued != null && batch.isNotEmpty && fresh.inputOk == true) {
          WidgetsBinding.instance.addPostFrameCallback((_) {
            if (mounted && stats == _stats) {
              stats.ack(_clock.elapsedMilliseconds - queued);
            }
          });
        }
      }
      final old = frame;
      if (dragPreviewEnabled && input.dragging && fresh.kind != 'same') {
        if (fresh.textureId != null &&
            fresh.textureId == old?.textureId &&
            fresh.control &&
            fresh.instant &&
            zoom == 0 &&
            fresh.inputOk != false) {
          _preview.observe(
            fresh.motionCopy,
            Size(fresh.width.toDouble(), fresh.height.toDouble()),
          );
        } else {
          _preview.clear();
        }
      }
      if (old == null) onFirstFrame?.call();
      // The native runner publishes the external texture independently. Only rebuild for
      // UI changes or a periodic refresh of the counters.
      final refresh =
          link != _Link.live ||
          old == null ||
          !old.sameSurface(fresh) ||
          (_controlWanted && !_inactive && !input.enabled) ||
          fresh.inputOk != null ||
          changingQuality ||
          mode != null ||
          _clock.elapsedMilliseconds >= _nextHud;
      void acceptFrame() {
        if (old?.width != fresh.width || old?.height != fresh.height) {
          pan = Offset.zero;
        }
        final resized =
            old?.width != fresh.width || old?.height != fresh.height;
        final intentional =
            changingQuality || (mode != null && fresh.inputOk == true);
        final targetChanged =
            old != null &&
            (old.desktop != fresh.desktop ||
                (!fresh.desktop && old.title != fresh.title));
        final denied =
            !fresh.control || (request == null && fresh.inputOk == false);
        if (denied || targetChanged) {
          _controlWanted = false;
          _disarm();
        } else if (resized ||
            intentional ||
            old?.instant != fresh.instant ||
            old?.ime != fresh.ime ||
            old?.winIme != fresh.winIme) {
          // Never carry a gesture across a coordinate or input-mode change.
          _disarm();
        }
        if (_controlWanted && !_inactive && !input.enabled) {
          input.enabled = true;
          rejected = false;
          keys.requestFocus();
        }
        if (fresh.displayModes == null) {
          _quality = 0;
          _appliedQuality = 0;
          _resolution = null;
        }
        if (!fresh.clipboard && frame?.clipboard == true) _forgetClip();
        if (request == null && fresh.inputOk != null) {
          rejected = fresh.inputOk == false;
        }
        input.desktop = fresh.desktop;
        input.instant = fresh.instant;
        input.ime = fresh.ime;
        input.winIme = fresh.winIme;
        input.pasteText = fresh.pasteText;
        if (!fresh.audio) listening = false;
        frame = fresh;
        link = _Link.live;
      }

      if (refresh) {
        _nextHud = _clock.elapsedMilliseconds + 200;
        setState(acceptFrame);
      } else {
        acceptFrame();
      }
      if (mode != null) {
        _notice(fresh.inputOk == true ? '已切换远端系统分辨率' : '远端未能切换分辨率，请重新选择。');
      }
      if (following && _receiveCopies && _canReceive && fresh.copied != null) {
        await _acceptCopy(fresh.copied!);
      }
      if (mounted && request != null && epoch == _clipEpoch && _canClip) {
        _clipResult(request, fresh);
      }
      // The old CustomPainter may still be used until the next paint.
      if (old?.image != null) {
        WidgetsBinding.instance.addPostFrameCallback((_) {
          old?.dispose();
        });
      }
      _waitingDesktop = false;
      backoff = 250;
      // The remote desktop can be moving even while this viewer has no
      // input focus. Keep pulling across a few duplicate capture samples.
      final now = _clock.elapsedMilliseconds;
      if (fresh.desktop &&
          (fresh.textureId != null || independent || connection.prefetched) &&
          fresh.kind != 'same') {
        _motionUntil = now + 120;
      }
      if (mounted) _presentMotion(fresh, now);
      final period = independent && fresh.textureId != null && now < _dragUntil
          ? 4
          : now < _motionUntil || (independent && input.dragging)
          ? 8
          : input.enabled
          ? 16
          : 40;
      delay =
          connection.prefetched ||
              input.pending ||
              _clipRequest != null ||
              _resolution != null ||
              _quality != _appliedQuality
          ? 0
          : math.max(0, period - watch.elapsedMilliseconds);
    } catch (error) {
      // A new window could have the same title. Only restore a desktop.
      if (frame?.desktop == false) _controlWanted = false;
      _disarm();
      if (!mounted || link == _Link.paused) return;
      listening = false;
      _resetStats();
      if (recoverLogin?.call(error) == true) {
        link = _Link.paused;
        return;
      }
      _waitingDesktop = error is StateError && error.message == 'desktop_wait';
      problem = connectionError(error);
      // PilotClient.next resets its decoder before rethrowing.
      setState(() => link = _Link.reconnecting);
      delay = _waitingDesktop ? 500 : backoff;
      if (!_waitingDesktop) backoff = math.min(4000, backoff * 2);
    } finally {
      busy = false;
      _frameBarrier = false;
      _scheduleInput();
      if (mounted &&
          (link != _Link.paused ||
              (input.pending &&
                  !_sendingInput &&
                  client?.independentInput != true))) {
        // At most one frame request in flight. A completed network read
        // already yielded to the event loop. Avoid another platform timer
        // between consecutive pulls in a drag burst.
        if (delay == 0 &&
            link == _Link.live &&
            _clock.elapsedMilliseconds < _dragUntil &&
            client?.independentInput == true &&
            frame?.textureId != null) {
          scheduleMicrotask(_poll);
        } else {
          timer = Timer(Duration(milliseconds: delay), _poll);
        }
      }
    }
  }

  void _toggleAudio() {
    if (listening) {
      client?.stopAudio();
      setState(() => listening = false);
    } else if (client?.startAudio() == true) {
      setState(() => listening = true);
    } else {
      _notice('无法开启远端声音');
    }
    if (input.enabled) keys.requestFocus();
  }

  void _toggle() {
    _resetStats();
    if (listening) client?.stopAudio();
    listening = false;
    _disarm(release: true);
    timer?.cancel();
    final resume = link == _Link.paused;
    client?.allowPrefetch = false;
    // Don't paint a frame captured before a long pause on resume.
    if (resume && client?.prefetched == true) client?.reset();
    setState(() => link = resume ? _Link.connecting : _Link.paused);
    if (resume || input.pending) _poll();
  }

  void _zoom(int next) {
    _nativeMotion.clear();
    _hideDrag();
    setState(() {
      if (zoom == 0 || next == 0) {
        pan = Offset.zero;
      } else {
        pan = pan * (next / zoom);
      }
      zoom = next;
    });
  }

  void _toggleControl() {
    if (input.enabled) {
      _controlWanted = false;
      setState(() => _disarm(release: true));
    } else if (!_inactive && frame?.control == true && link == _Link.live) {
      setState(() {
        _controlWanted = true;
        rejected = false;
        input.enabled = true;
      });
      keys.requestFocus();
    }
  }

  Widget _bar(double width) {
    bool compact = width < 810;
    final paused = link == _Link.paused;
    final modes = frame?.displayModes;
    final menu = modes != null && link == _Link.live;
    if (menu && width < 970) compact = true;
    return Container(
      height: compact ? 50 : 56,
      decoration: const BoxDecoration(
        color: panel,
        border: Border(bottom: BorderSide(color: border)),
      ),
      padding: EdgeInsets.symmetric(horizontal: compact ? 8 : 22),
      child: Row(
        children: [
          if (!compact) ...[
            const PilotLogo(36),
            const SizedBox(width: 11),
            const Text(
              'DesktopPilot',
              style: TextStyle(
                fontSize: 19,
                fontWeight: FontWeight.w700,
                letterSpacing: -.5,
              ),
            ),
            const SizedBox(width: 18),
            const SizedBox(
              height: 23,
              child: VerticalDivider(color: border, width: 1),
            ),
            const SizedBox(width: 18),
            Expanded(
              child: Text(
                frame?.desktop == true ? '整个桌面' : frame?.title ?? '远程窗口',
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
              ),
            ),
            const SizedBox(width: 12),
          ],
          if (input.full && input.ime && width >= (menu ? 530 : 450)) ...[
            if (input.composing)
              IconButton(
                tooltip: input.winIme
                    ? '切换 Windows 输入法 (F4)，轻按 Shift 切换中英文'
                    : '切换 Mac 输入法 (F4)',
                icon: const Icon(Icons.language, color: accent),
                onPressed: () {
                  input.switchIme();
                  keys.requestFocus();
                },
              ),
            Tooltip(
              message: '切换远端按键与直接输入文本',
              child: TextButton(
                onPressed: () {
                  setState(() => input.useRemoteKeys = !input.useRemoteKeys);
                  keys.requestFocus();
                },
                child: Text(
                  input.useRemoteKeys
                      ? (input.winIme ? 'Win 输入法' : 'Mac 输入法')
                      : '直接文本',
                ),
              ),
            ),
          ],
          if (input.full && width >= (menu ? 432 : 375))
            IconButton(
              tooltip: '切换远端应用',
              onPressed: () {
                input.shortcut('tab');
                keys.requestFocus();
              },
              icon: const Icon(Icons.switch_left_rounded, color: accent),
            ),
          if (frame?.control == true && link == _Link.live)
            TextButton(
              onPressed: _toggleControl,
              style: TextButton.styleFrom(
                backgroundColor: input.enabled ? accent : rail,
                foregroundColor: input.enabled ? Colors.white : accent,
                padding: const EdgeInsets.symmetric(horizontal: 10),
                minimumSize: const Size(52, 36),
              ),
              child: Text(input.enabled ? '退出控制' : (compact ? '控制' : '启用控制')),
            )
          else ...[
            const Icon(Icons.visibility_outlined, size: 16, color: muted),
            const SizedBox(width: 5),
            const Text('只读', style: TextStyle(color: muted, fontSize: 13)),
          ],
          if (compact) const Spacer() else const SizedBox(width: 14),
          if (menu)
            ResolutionMenu(
              info: modes,
              received: (frame!.width, frame!.height),
              control: input.full,
              quality: _quality,
              onQuality: _setQuality,
              onMode: _setMode,
            ),
          if (!menu || width >= 360)
            Container(
              padding: const EdgeInsets.all(3),
              decoration: BoxDecoration(
                color: rail,
                borderRadius: BorderRadius.circular(11),
              ),
              child: Row(
                children: [
                  for (final (i, label) in ['适应', '1:1', '2×'].indexed)
                    Tooltip(
                      message: 'F${i + 1}  ${['适应窗口', '原始像素', '两倍放大'][i]}',
                      child: TextButton(
                        onPressed: () => _zoom(i),
                        style: TextButton.styleFrom(
                          backgroundColor: zoom == i ? accent : rail,
                          foregroundColor: zoom == i ? Colors.white : muted,
                          shape: RoundedRectangleBorder(
                            borderRadius: BorderRadius.circular(8),
                          ),
                          minimumSize: Size(compact ? 46 : 78, 34),
                          padding: EdgeInsets.symmetric(
                            horizontal: compact ? 6 : 12,
                          ),
                          tapTargetSize: MaterialTapTargetSize.shrinkWrap,
                        ),
                        child: Row(
                          children: [
                            Text(
                              label,
                              style: const TextStyle(
                                fontWeight: FontWeight.w700,
                              ),
                            ),
                            if (!compact) ...[
                              const SizedBox(width: 10),
                              Text(
                                'F${i + 1}',
                                style: const TextStyle(fontSize: 11),
                              ),
                            ],
                          ],
                        ),
                      ),
                    ),
                ],
              ),
            ),
          SizedBox(width: compact ? 4 : 16),
          IconButton(
            tooltip: paused ? '继续接收' : '暂停接收',
            onPressed: _toggle,
            icon: Icon(
              paused ? Icons.play_arrow_rounded : Icons.pause_rounded,
              color: paused ? accent : PilotColors.ink,
            ),
          ),
        ],
      ),
    );
  }

  Widget _footer(double width) {
    final f = frame;
    final label = switch (link) {
      _Link.live =>
        rejected
            ? '操作被拒绝'
            : input.enabled
            ? '控制中'
            : '实时',
      _Link.paused => '已暂停',
      _Link.reconnecting => _waitingDesktop ? '等待桌面' : '重连中',
      _Link.connecting => '连接中',
    };
    final color = link == _Link.live && !rejected
        ? accent
        : const Color(0xffa3510d);
    final kind = switch (f?.kind) {
      'same' => '画面静止',
      'patch' => '局部更新',
      'full' => '完整画面',
      'h264' || 'hevc' => '视频预览',
      _ => '',
    };
    return Container(
      height: 40,
      decoration: const BoxDecoration(
        color: panel,
        border: Border(top: BorderSide(color: border)),
      ),
      padding: EdgeInsets.symmetric(horizontal: width < 620 ? 10 : 22),
      child: DefaultTextStyle(
        style: const TextStyle(
          color: muted,
          fontSize: 12,
          fontFamily: "Roboto",
          fontFeatures: [ui.FontFeature.tabularFigures()],
        ),
        child: Row(
          children: [
            Icon(Icons.circle, size: 9, color: color),
            const SizedBox(width: 8),
            Text(
              label,
              style: TextStyle(color: color, fontWeight: FontWeight.bold),
            ),
            if (f != null) ...[
              const SizedBox(width: 18),
              Text('${f.width} × ${f.height}'),
              if (_canReceive)
                IconButton(
                  tooltip: _receiveCopies ? '暂停接收远端复制的文本' : '接收远端复制的文本',
                  onPressed: () =>
                      setState(() => _receiveCopies = !_receiveCopies),
                  icon: Icon(
                    _receiveCopies
                        ? Icons.content_paste_go
                        : Icons.content_paste_off,
                    size: 19,
                    color: _receiveCopies ? accent : muted,
                  ),
                ),
              if (_canClip) _clipboardButton(),
              if (f.audio && link == _Link.live)
                IconButton(
                  tooltip: listening ? '静音' : '播放远端声音',
                  icon: Icon(
                    listening
                        ? Icons.volume_up_rounded
                        : Icons.volume_off_rounded,
                    color: listening ? accent : muted,
                    size: 20,
                  ),
                  onPressed: _toggleAudio,
                ),
              if (frame?.desktop == true && width < 810 && width > 390)
                const Text('   桌面')
              else if (width > 780 && zoom > 0 && !input.full)
                const Text('     拖动平移'),
              const Spacer(),
              if (width > 490) Text('$kind    '),
              if (width > 690) Text('${f.controls} 个控件    '),
              if (width > 390)
                Text(
                  f.bytes < 1024
                      ? '${f.bytes} B    '
                      : '${(f.bytes / 1024).toStringAsFixed(1)} KiB    ',
                ),
              if (!_canClip || width > 350)
                Tooltip(
                  message: _stats.summary,
                  child: GestureDetector(
                    onTap: () => _notice(_stats.summary, seconds: 7),
                    child: Text('${f.ms.round()} ms'),
                  ),
                ),
              if (width > 620) Text('    #${f.seq}'),
            ] else
              const Spacer(),
            IconButton(
              tooltip: '关于 DesktopPilot',
              visualDensity: VisualDensity.compact,
              icon: const Icon(
                Icons.info_outline_rounded,
                size: 18,
                color: muted,
              ),
              onPressed: () => showPilotAbout(context),
            ),
          ],
        ),
      ),
    );
  }

  Widget _screen() {
    final image = frame;
    final dpr = MediaQuery.devicePixelRatioOf(context);
    return LayoutBuilder(
      builder: (context, limits) {
        final size = limits.biggest;
        final canPan =
            image != null &&
            zoom != 0 &&
            (image.width * zoom > size.width * dpr ||
                image.height * zoom > size.height * dpr);
        final visible = image == null
            ? Offset.zero
            : _framePan(image, size, dpr, zoom, pan);
        final pixels = image == null
            ? null
            : _Pixels(image, zoom, visible, dpr);
        Offset? mapPoint(Offset position, {bool clamp = false}) {
          if (!input.enabled || pixels == null) return null;
          final dst = pixels.destination(size);
          if (!clamp && !dst.contains(position)) return null;
          return Offset(
            ((position.dx - dst.left) * image!.width / dst.width).clamp(
              0.0,
              image.width - 0.001,
            ),
            ((position.dy - dst.top) * image.height / dst.height).clamp(
              0.0,
              image.height - 0.001,
            ),
          );
        }

        void send(Offset position, {bool right = false, double? scroll}) {
          final point = mapPoint(position);
          if (point == null) return;
          keys.requestFocus();
          if (scroll != null) {
            input.scroll(point, scroll);
          } else {
            input.click(point, right: right);
          }
        }

        return Stack(
          key: _viewport,
          fit: StackFit.expand,
          children: [
            if (image != null)
              Focus(
                focusNode: keys,
                canRequestFocus: true,
                onKeyEvent: input.key,
                onFocusChange: (focused) {
                  if (!focused) {
                    input.cancelPointer();
                    _hideDrag();
                  }
                },
                child: Listener(
                  onPointerDown: input.fast
                      ? (e) {
                          if (e.buttons != kPrimaryButton) return;
                          final point = mapPoint(e.localPosition);
                          if (point == null) return;
                          keys.requestFocus();
                          _hideDrag();
                          _nativeMotion.clear();
                          input.press(e.pointer, point);
                          if (dragPreviewEnabled &&
                              zoom == 0 &&
                              image.textureId != null) {
                            _preview.start(point);
                          }
                        }
                      : null,
                  onPointerMove: input.fast
                      ? (e) {
                          final point = mapPoint(e.localPosition, clamp: true);
                          if (point == null) return;
                          final wasDragging = input.dragging;
                          input.motion(e.pointer, point);
                          if (dragPreviewEnabled && input.dragging) {
                            _preview.move(point);
                          } else if (!wasDragging &&
                              input.dragging &&
                              zoom == 0 &&
                              image.textureId != null &&
                              pixels != null) {
                            final dst = pixels
                                .destination(size)
                                .shift(e.position - e.localPosition);
                            _dragSurface = true;
                            setDragSurface(
                              image.textureId!,
                              Rect.fromLTRB(
                                dst.left * dpr,
                                dst.top * dpr,
                                dst.right * dpr,
                                dst.bottom * dpr,
                              ),
                            );
                          }
                        }
                      : null,
                  onPointerUp: input.fast
                      ? (e) {
                          input.release(e.pointer, mapPoint(e.localPosition));
                          _endDrag();
                        }
                      : null,
                  onPointerCancel: input.fast
                      ? (e) {
                          input.release(e.pointer, null);
                          _hideDrag();
                        }
                      : null,
                  onPointerSignal: (e) {
                    if (e is PointerScrollEvent) {
                      send(e.localPosition, scroll: e.scrollDelta.dy);
                    }
                  },
                  child: MouseRegion(
                    onHover: input.full
                        ? (e) {
                            final point = mapPoint(e.localPosition);
                            if (point != null) input.move(point);
                          }
                        : null,
                    cursor: input.full
                        ? SystemMouseCursors.basic
                        : input.enabled
                        ? SystemMouseCursors.click
                        : canPan
                        ? SystemMouseCursors.grab
                        : SystemMouseCursors.basic,
                    child: GestureDetector(
                      behavior: HitTestBehavior.opaque,
                      onTapUp: input.enabled && !input.fast
                          ? (e) => send(e.localPosition)
                          : null,
                      onSecondaryTapUp: input.enabled
                          ? (e) => send(e.localPosition, right: true)
                          : null,
                      dragStartBehavior: DragStartBehavior.down,
                      onPanStart: input.full && !input.fast
                          ? (e) {
                              keys.requestFocus();
                              input.origin = mapPoint(e.localPosition);
                            }
                          : null,
                      onPanCancel: input.full && !input.fast
                          ? () => input.origin = null
                          : null,
                      onPanEnd: input.full && !input.fast
                          ? (e) => input.drag(mapPoint(e.localPosition))
                          : null,
                      onPanUpdate: !canPan || input.full
                          ? null
                          : (event) {
                              _nativeMotion.clear();
                              setState(() {
                                final current = _framePan(
                                  image,
                                  size,
                                  dpr,
                                  zoom,
                                  pan,
                                );
                                pan = _framePan(
                                  image,
                                  size,
                                  dpr,
                                  zoom,
                                  current + event.delta * dpr,
                                );
                              });
                            },
                      child: Stack(
                        fit: StackFit.expand,
                        children: [
                          if (image.textureId != null)
                            Positioned.fromRect(
                              rect: pixels!.destination(size),
                              child: Texture(
                                textureId: image.textureId!,
                                filterQuality: zoom == 0
                                    ? FilterQuality.low
                                    : FilterQuality.none,
                              ),
                            )
                          else
                            RepaintBoundary(
                              child: CustomPaint(painter: pixels),
                            ),
                          if (dragPreviewEnabled &&
                              zoom == 0 &&
                              image.textureId != null &&
                              pixels != null)
                            Positioned.fromRect(
                              rect: pixels.destination(size),
                              child: PreviewLayer(
                                preview: _preview,
                                texture: image.textureId!,
                                remote: Size(
                                  image.width.toDouble(),
                                  image.height.toDouble(),
                                ),
                                dest: pixels.destination(size),
                              ),
                            ),
                          if (input.full &&
                              frame?.pointer != null &&
                              pixels != null)
                            Positioned.fromRect(
                              rect: pixels
                                  .destination(size)
                                  .intersect(Offset.zero & size),
                              child: MouseRegion(
                                cursor: frame!.pointer!,
                                opaque: false,
                              ),
                            ),
                        ],
                      ),
                    ),
                  ),
                ),
              ),
            if (image == null || link == _Link.reconnecting)
              ColoredBox(
                color: _waitingDesktop
                    ? const Color(0xfff2f6fd)
                    : const Color(0xf5f2f6fd),
                child: Center(
                  child: Column(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      if (link == _Link.paused)
                        const Icon(
                          Icons.pause_circle_outline,
                          size: 32,
                          color: accent,
                        )
                      else
                        const SizedBox.square(
                          dimension: 26,
                          child: CircularProgressIndicator(
                            strokeWidth: 2,
                            color: accent,
                          ),
                        ),
                      const SizedBox(height: 17),
                      Text(
                        switch (link) {
                          _Link.reconnecting => problem ?? '连接中断，正在重试…',
                          _Link.paused => '已暂停接收',
                          _ => '正在连接远程窗口…',
                        },
                        style: const TextStyle(color: muted),
                        textAlign: TextAlign.center,
                      ),
                      if (link == _Link.reconnecting &&
                          !_waitingDesktop &&
                          replaceInvite != null) ...[
                        const SizedBox(height: 18),
                        FilledButton.tonalIcon(
                          onPressed: replaceInvite,
                          icon: const Icon(Icons.link),
                          label: const Text('更换邀请链接'),
                        ),
                      ],
                    ],
                  ),
                ),
              ),
          ],
        );
      },
    );
  }

  @override
  Widget build(BuildContext context) {
    _visibleRoute = ModalRoute.isCurrentOf(context) == true;
    if (!_visibleRoute) {
      _nativeMotion.clear();
      _hideDrag();
    }
    setRemoteKeyboard(input.composing);
    return CallbackShortcuts(
      bindings: {
        if (canFullscreen)
          const SingleActivator(LogicalKeyboardKey.f11): toggleFullscreen,
        const SingleActivator(LogicalKeyboardKey.f1): () => _zoom(0),
        const SingleActivator(LogicalKeyboardKey.f2): () => _zoom(1),
        const SingleActivator(LogicalKeyboardKey.f3): () => _zoom(2),
      },
      child: Focus(
        autofocus: true,
        child: Scaffold(
          body: SafeArea(
            child: LayoutBuilder(
              builder: (context, limits) {
                final width = limits.maxWidth;
                return ValueListenableBuilder<bool>(
                  valueListenable: fullscreen,
                  builder: (_, full, child) => Column(
                    children: [
                      if (!full) _bar(width),
                      Expanded(child: _screen()),
                      if (!full) _footer(width),
                    ],
                  ),
                );
              },
            ),
          ),
        ),
      ),
    );
  }
}

// Pan is measured in physical display pixels. Avoid subpixel glyph edges at 1:1.
Offset clampPan(ui.Image image, Size view, double dpr, int zoom, Offset pan) =>
    _clampPan(image.width, image.height, view, dpr, zoom, pan);
Offset _framePan(
  PilotFrame image,
  Size view,
  double dpr,
  int zoom,
  Offset pan,
) => _clampPan(image.width, image.height, view, dpr, zoom, pan);
Offset _clampPan(
  int width,
  int height,
  Size view,
  double dpr,
  int zoom,
  Offset pan,
) {
  final x = math.max(0.0, (width * zoom - view.width * dpr) / 2);
  final y = math.max(0.0, (height * zoom - view.height * dpr) / 2);
  return Offset(pan.dx.clamp(-x, x), pan.dy.clamp(-y, y));
}

class _Pixels extends CustomPainter {
  const _Pixels(this.image, this.zoom, this.pan, this.dpr);
  final PilotFrame image;
  final int zoom;
  final Offset pan;
  final double dpr;

  Rect destination(Size size) {
    final width = size.width * dpr, height = size.height * dpr;
    final scale = zoom == 0
        ? math.min(width / image.width, height / image.height)
        : zoom.toDouble();
    final w = image.width * scale, h = image.height * scale;
    final x = ((width - w) / 2 + pan.dx).roundToDouble();
    final y = ((height - h) / 2 + pan.dy).roundToDouble();
    return Rect.fromLTWH(x / dpr, y / dpr, w / dpr, h / dpr);
  }

  @override
  void paint(Canvas canvas, Size size) {
    final dst = destination(size);
    canvas.clipRect(Offset.zero & size);
    final paint = Paint()
      ..filterQuality =
          zoom != 0 || (dst.width * dpr - image.width).abs() < 0.001
          ? FilterQuality.none
          : dst.width * dpr < image.width * 0.5 && image.patch == null
          ? FilterQuality.medium
          : FilterQuality.low;
    canvas.drawImageRect(
      image.image!,
      Rect.fromLTWH(0, 0, image.width.toDouble(), image.height.toDouble()),
      dst,
      paint,
    );
    image.patch?.paint(canvas, dst, image.width, image.height, paint);
  }

  @override
  bool shouldRepaint(_Pixels old) =>
      old.image != image ||
      old.pan != pan ||
      old.zoom != zoom ||
      old.dpr != dpr;
}
