import 'dart:async';
import 'dart:convert';
import 'dart:math' as math;
import 'dart:ui' as ui;

import 'package:flutter/foundation.dart' show defaultTargetPlatform, kIsWeb;
import 'package:flutter/gestures.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'pilot_logo.dart';
import 'client.dart';
import 'pilot_about.dart';
import 'session_stats.dart';
import 'remote_input.dart';
import 'shell_native.dart' if (dart.library.js_interop) 'shell_web.dart';

const mint = Color(0xff75e4c9);
const muted = Color(0xffa5b6ca);
const panel = Color(0xff141e2b);
const ink = Color(0xff0b131e);
const border = Color(0xff273547);

bool validClipText(String text) =>
    text.isNotEmpty &&
    text.length <= 2048 &&
    !text.contains('\u0000') &&
    utf8.encode(text).length <= 2048 &&
    !RegExp(
      r'pilot(?:\+(?:tls|relay|ai|file))?://|#web=',
      caseSensitive: false,
    ).hasMatch(text);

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
    theme: ThemeData(
      brightness: Brightness.dark,
      fontFamily: "Roboto",
      scaffoldBackgroundColor: ink,
      colorScheme: const ColorScheme.dark(
        primary: mint,
        onPrimary: ink,
        surface: panel,
      ),
    ),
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

class _PilotViewerState extends State<PilotViewer> {
  PilotClient? client;
  final _clock = Stopwatch()..start();
  SessionStats _stats = SessionStats();
  int? _queuedAt;

  void _resetStats() {
    _stats = SessionStats();
    _clock.reset();
    _queuedAt = null;
  }

  late final input = RemoteInput(wake: _wake);
  final keys = FocusNode();
  bool rejected = false;
  bool listening = false;
  late final AppLifecycleListener lifecycle;
  bool _restoreControl = false;
  bool _receiveCopies = true;
  bool get _canReceive =>
      !kIsWeb &&
      defaultTargetPlatform == TargetPlatform.windows &&
      link == _Link.live &&
      frame?.copyOut == true &&
      frame?.desktop == true &&
      frame?.control == true;
  Future<void> _acceptCopy(String text) async {
    if (!validClipText(text)) return;
    try {
      await Clipboard.setData(ClipboardData(text: text));
    } catch (_) {
      if (mounted) _notice('写入 Windows 剪贴板失败，请重新复制。');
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

  @override
  void initState() {
    super.initState();
    lifecycle = AppLifecycleListener(
      onInactive: () {
        if (mounted && input.enabled) {
          setState(() {
            _disarm(release: true);
            _restoreControl =
                !kIsWeb && defaultTargetPlatform == TargetPlatform.windows;
          });
          setRemoteKeyboard(false);
        }
      },
      onResume: () {
        if (!mounted || !_restoreControl) return;
        _restoreControl = false;
        if (link != _Link.live || frame?.control != true) return;
        setState(() => input.enabled = true);
        keys.requestFocus();
      },
    );
    link = widget.initiallyPaused ? _Link.paused : _Link.connecting;
    if (link != _Link.paused) timer = Timer(Duration.zero, _poll);
  }

  @override
  void dispose() {
    timer?.cancel();
    lifecycle.dispose();
    _disarm();
    setRemoteKeyboard(false);
    keys.dispose();
    client?.close();
    frame?.image.dispose();
    super.dispose();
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
    // Reconnects, permission changes, pauses and rejected input cancel restoration.
    _restoreControl = false;
    _forgetClip();
    _queuedAt = null;
    input.disarm(release: release);
  }

  void _notice(String text) {
    if (!mounted) return;
    ScaffoldMessenger.of(context)
      ..hideCurrentSnackBar()
      ..showSnackBar(
        SnackBar(
          behavior: SnackBarBehavior.floating,
          margin: const EdgeInsets.fromLTRB(12, 0, 12, 54),
          content: Text(text),
          duration: const Duration(seconds: 2),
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
        if (text == null || !validClipText(text)) {
          setState(_forgetClip);
          _notice('仅支持 2048 字节以内的纯文本，不传输邀请链接。');
          return;
        }
        event['text'] = text;
        if (utf8.encode(jsonEncode([event])).length > 3700) {
          setState(_forgetClip);
          _notice('编码后文本过长，请分段发送。');
          return;
        }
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
        icon: const Icon(Icons.copy_rounded, color: mint, size: 20),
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

  void _wake() {
    if (input.pending) _queuedAt ??= _clock.elapsedMilliseconds;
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
      final batch = input.drain();
      final queued = _queuedAt;
      _queuedAt = input.pending ? _clock.elapsedMilliseconds : null;
      final stats = _stats;
      final epoch = _clipEpoch;
      final request = batch.isEmpty && _canClip ? _clipRequest : null;
      if (request != null) _clipRequest = null;
      final following = _receiveCopies && _canReceive;
      connection.followCopies = following;
      final fresh = await connection.next(
        input: request == null ? batch : [request],
      );
      if (!mounted || link == _Link.paused) {
        fresh.image.dispose();
        return;
      }
      if (stats == _stats) {
        stats.frame(_clock.elapsedMilliseconds, fresh.bytes, fresh.ms.round());
        if (queued != null && batch.isNotEmpty && fresh.inputOk == true) {
          WidgetsBinding.instance.addPostFrameCallback((_) {
            if (mounted && stats == _stats) {
              stats.ack(_clock.elapsedMilliseconds - queued);
            }
          });
        }
      }
      final old = frame?.image;
      if (old == null) onFirstFrame?.call();
      setState(() {
        if (old?.width != fresh.image.width ||
            old?.height != fresh.image.height) {
          pan = Offset.zero;
        }
        if (!fresh.control ||
            (request == null && fresh.inputOk == false) ||
            old?.width != fresh.image.width ||
            old?.height != fresh.image.height ||
            frame?.desktop != fresh.desktop ||
            frame?.instant != fresh.instant ||
            frame?.ime != fresh.ime ||
            (!fresh.desktop && frame?.title != fresh.title)) {
          _disarm();
        }
        if (!fresh.clipboard && frame?.clipboard == true) _forgetClip();
        if (request == null && fresh.inputOk != null) {
          rejected = fresh.inputOk == false;
        }
        input.desktop = fresh.desktop;
        input.instant = fresh.instant;
        input.ime = fresh.ime;
        if (!fresh.audio) listening = false;
        frame = fresh;
        link = _Link.live;
      });
      if (following && _receiveCopies && _canReceive && fresh.copied != null) {
        await _acceptCopy(fresh.copied!);
      }
      if (mounted && request != null && epoch == _clipEpoch && _canClip) {
        _clipResult(request, fresh);
      }
      // The old CustomPainter may still be used until the next paint.
      if (old != null) {
        WidgetsBinding.instance.addPostFrameCallback((_) {
          old.dispose();
        });
      }
      backoff = 250;
      delay = input.pending || _clipRequest != null
          ? 0
          : math.max(0, (input.enabled ? 16 : 40) - watch.elapsedMilliseconds);
    } catch (error) {
      _disarm();
      if (!mounted || link == _Link.paused) return;
      listening = false;
      _resetStats();
      problem = connectionError(error);
      // PilotClient.next resets its decoder before rethrowing.
      setState(() => link = _Link.reconnecting);
      delay = backoff;
      backoff = math.min(4000, backoff * 2);
    } finally {
      busy = false;
      if (mounted && (link != _Link.paused || input.pending)) {
        timer = Timer(Duration(milliseconds: delay), _poll);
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
      ScaffoldMessenger.of(
        context,
      ).showSnackBar(const SnackBar(content: Text('无法开启远端声音')));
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
    setState(() => link = resume ? _Link.connecting : _Link.paused);
    if (resume || input.pending) _poll();
  }

  void _zoom(int next) {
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
      setState(() => _disarm(release: true));
    } else if (frame?.control == true && link == _Link.live) {
      setState(() {
        rejected = false;
        input.enabled = true;
      });
      keys.requestFocus();
    }
  }

  Widget _bar(bool compact) {
    final paused = link == _Link.paused;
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
          if (input.full &&
              input.ime &&
              MediaQuery.sizeOf(context).width >= 450) ...[
            if (input.composing)
              IconButton(
                tooltip: '切换 Mac 输入法 (F4)',
                icon: const Icon(Icons.language, color: mint),
                onPressed: () {
                  input.switchIme();
                  keys.requestFocus();
                },
              ),
            Tooltip(
              message: '切换 Mac 按键与直接输入文本',
              child: TextButton(
                onPressed: () {
                  setState(() => input.useMacKeys = !input.useMacKeys);
                  keys.requestFocus();
                },
                child: Text(input.useMacKeys ? 'Mac 输入法' : '直接文本'),
              ),
            ),
          ],
          if (input.full && MediaQuery.sizeOf(context).width >= 375)
            IconButton(
              tooltip: '切换远端应用',
              onPressed: () {
                input.shortcut('tab');
                keys.requestFocus();
              },
              icon: const Icon(Icons.switch_left_rounded, color: mint),
            ),
          if (frame?.control == true && link == _Link.live)
            TextButton(
              onPressed: _toggleControl,
              style: TextButton.styleFrom(
                backgroundColor: input.enabled ? mint : ink,
                foregroundColor: input.enabled ? ink : mint,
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
          if (compact) const Spacer() else const SizedBox(width: 22),
          Container(
            padding: const EdgeInsets.all(3),
            decoration: BoxDecoration(
              color: ink,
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
                        backgroundColor: zoom == i ? mint : ink,
                        foregroundColor: zoom == i ? ink : muted,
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
                            style: const TextStyle(fontWeight: FontWeight.w700),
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
              color: paused ? mint : Colors.white,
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
      _Link.reconnecting => '重连中',
      _Link.connecting => '连接中',
    };
    final color = link == _Link.live && !rejected
        ? mint
        : const Color(0xffffcc87);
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
              Text('${f.image.width} × ${f.image.height}'),
              if (_canReceive)
                IconButton(
                  tooltip: _receiveCopies ? '暂停接收 Mac 复制的文本' : '接收 Mac 复制的文本',
                  onPressed: () =>
                      setState(() => _receiveCopies = !_receiveCopies),
                  icon: Icon(
                    _receiveCopies
                        ? Icons.content_paste_go
                        : Icons.content_paste_off,
                    size: 19,
                    color: _receiveCopies ? mint : muted,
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
                    color: listening ? mint : muted,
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
                    onTap: () => _notice(_stats.summary),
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
    final image = frame?.image;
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
            : clampPan(image, size, dpr, zoom, pan);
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
          fit: StackFit.expand,
          children: [
            if (image != null)
              Focus(
                focusNode: keys,
                canRequestFocus: true,
                onKeyEvent: input.key,
                onFocusChange: (focused) {
                  if (!focused) input.cancelPointer();
                },
                child: Listener(
                  onPointerDown: input.fast
                      ? (e) {
                          if (e.buttons != kPrimaryButton) return;
                          final point = mapPoint(e.localPosition);
                          if (point == null) return;
                          keys.requestFocus();
                          input.press(e.pointer, point);
                        }
                      : null,
                  onPointerMove: input.fast
                      ? (e) {
                          final point = mapPoint(e.localPosition, clamp: true);
                          if (point != null) input.motion(e.pointer, point);
                        }
                      : null,
                  onPointerUp: input.fast
                      ? (e) =>
                            input.release(e.pointer, mapPoint(e.localPosition))
                      : null,
                  onPointerCancel: input.fast
                      ? (e) => input.release(e.pointer, null)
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
                              setState(() {
                                final current = clampPan(
                                  image,
                                  size,
                                  dpr,
                                  zoom,
                                  pan,
                                );
                                pan = clampPan(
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
                          RepaintBoundary(child: CustomPaint(painter: pixels)),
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
                color: const Color(0xdb0b131e),
                child: Center(
                  child: Column(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      if (link == _Link.paused)
                        const Icon(
                          Icons.pause_circle_outline,
                          size: 32,
                          color: mint,
                        )
                      else
                        const SizedBox.square(
                          dimension: 26,
                          child: CircularProgressIndicator(
                            strokeWidth: 2,
                            color: mint,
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
                      if (!full) _bar(width < 810),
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
Offset clampPan(ui.Image image, Size view, double dpr, int zoom, Offset pan) {
  final x = math.max(0.0, (image.width * zoom - view.width * dpr) / 2);
  final y = math.max(0.0, (image.height * zoom - view.height * dpr) / 2);
  return Offset(pan.dx.clamp(-x, x), pan.dy.clamp(-y, y));
}

class _Pixels extends CustomPainter {
  const _Pixels(this.image, this.zoom, this.pan, this.dpr);
  final ui.Image image;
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
    canvas.drawImageRect(
      image,
      Rect.fromLTWH(0, 0, image.width.toDouble(), image.height.toDouble()),
      dst,
      Paint()
        ..filterQuality =
            zoom != 0 || (dst.width * dpr - image.width).abs() < 0.001
            ? FilterQuality.none
            : dst.width * dpr < image.width * 0.5
            ? FilterQuality.medium
            : FilterQuality.low,
    );
  }

  @override
  bool shouldRepaint(_Pixels old) =>
      old.image != image ||
      old.pan != pan ||
      old.zoom != zoom ||
      old.dpr != dpr;
}
