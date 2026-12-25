import 'dart:async';
import 'dart:convert';
import 'dart:ui' as ui;
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:pilot_viewer/client.dart';
import 'package:pilot_viewer/display_modes.dart';
import 'package:pilot_viewer/main.dart';
import 'package:pilot_viewer/remote_input.dart';

class _Feed extends PilotClient {
  final events = <PilotEvent>[];
  bool lane = false;
  bool buffered = false;
  bool prefetchAllowed = false;
  @override
  set allowPrefetch(bool value) => prefetchAllowed = value;
  int bufferedReads = 0;
  @override
  bool get prefetched => buffered;
  Completer<void>? videoGate, inputGate;
  final sent = <PilotEvent>[];
  @override
  bool get independentInput => lane;
  @override
  Future<void> sendInput(int base, List<PilotEvent> batch) async {
    expect(base, seq);
    sent.addAll(batch);
    await inputGate?.future;
  }

  DisplayModes? modes;
  int receivedQuality = 0;
  @override
  set quality(int value) => receivedQuality = value;
  int seq = 0;
  bool control = true, fail = false;
  bool? ack;
  bool copyOut = false, following = false;
  String? copied;
  @override
  set followCopies(bool value) => following = value;
  bool audio = false, clipboard = false, pasteText = false;
  int starts = 0, stops = 0;
  @override
  bool startAudio() {
    starts++;
    return true;
  }

  @override
  void stopAudio() {
    stops++;
  }

  bool desktop = false, instant = false, ime = false, winIme = false;
  @override
  Future<PilotFrame> next({List<PilotEvent> input = const []}) async {
    if (buffered) {
      expect(input, isEmpty);
      expect(receivedQuality, 0);
      bufferedReads++;
      buffered = false;
    }
    events.addAll(input);
    if (videoGate != null) await videoGate!.future;
    if (fail) throw StateError('disconnected');
    final recorder = ui.PictureRecorder();
    ui.Canvas(recorder);
    final picture = recorder.endRecording();
    final image = picture.toImageSync(400, 300);
    picture.dispose();
    final text = copied;
    copied = null;
    return PilotFrame(
      image,
      ++seq,
      'Demo',
      'full',
      0,
      100,
      2,
      displayModes: modes,
      copyOut: copyOut,
      copied: text,
      audio: audio,
      clipboard: clipboard,
      pasteText: pasteText,
      clipText: input.firstOrNull?['kind'] == 'clipRead' ? 'remote' : null,
      control: control,
      desktop: desktop,
      instant: instant,
      ime: ime,
      winIme: winIme,
      inputOk: ack,
    );
  }
}

void main() {
  testWidgets(
    'desktop reconnect and input mode changes preserve the local choice',
    (tester) async {
      final feed = _Feed()
        ..desktop = true
        ..instant = true;
      await tester.binding.setSurfaceSize(const Size(1024, 768));
      addTearDown(() => tester.binding.setSurfaceSize(null));
      await tester.pumpWidget(
        MaterialApp(home: PilotViewer(createClient: () => feed)),
      );
      Future<void> tick() => tester.pump(const Duration(milliseconds: 100));
      Future<void> reconnect() async {
        feed.fail = true;
        await tick();
        expect(find.text('重连中'), findsOneWidget);
        feed.fail = false;
        await tester.pump(const Duration(milliseconds: 500));
        await tick();
      }

      await tick();
      expect(find.text('退出控制'), findsOneWidget);
      await reconnect();
      expect(find.text('退出控制'), findsOneWidget);
      feed.ime = true;
      await tick();
      expect(find.text('退出控制'), findsOneWidget);
      await tester.tap(find.text('退出控制'));
      await tick();
      await reconnect();
      expect(find.text('启用控制'), findsOneWidget);
      await tester.tapAt(const Offset(512, 392));
      await tick();
      expect(feed.events, isEmpty);
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets(
    'stale input is dropped and a fresh authorized frame restores control',
    (tester) async {
      final feed = _Feed()
        ..desktop = true
        ..instant = true
        ..lane = true;
      await tester.binding.setSurfaceSize(const Size(1024, 768));
      addTearDown(() => tester.binding.setSurfaceSize(null));
      await tester.pumpWidget(
        MaterialApp(home: PilotViewer(createClient: () => feed)),
      );
      await tester.pump(const Duration(milliseconds: 50));
      feed.videoGate = Completer<void>();
      feed.inputGate = Completer<void>();
      await tester.pump(const Duration(milliseconds: 80));
      await tester.tapAt(const Offset(512, 392));
      await tester.pump();
      expect(feed.sent, hasLength(1));
      feed.inputGate!.completeError(StateError('expired_frame'));
      await tester.pump();
      await tester.pump();
      expect(find.text('启用控制'), findsOneWidget);
      feed.inputGate = null;
      feed.videoGate!.complete();
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 100));
      expect(find.text('退出控制'), findsOneWidget);
      expect(feed.sent, hasLength(1));
      await tester.tapAt(const Offset(600, 392));
      await tester.pump();
      expect(feed.sent, hasLength(2));
      expect(feed.sent.last['x'], isNot(feed.sent.first['x']));
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets('software prefetch requires a live desktop and stops on pause', (
    tester,
  ) async {
    final feed = _Feed()..control = false;
    await tester.pumpWidget(
      MaterialApp(home: PilotViewer(createClient: () => feed)),
    );
    for (var i = 0; i < 3; i++) {
      await tester.pump(const Duration(milliseconds: 100));
    }
    expect(feed.seq, greaterThan(1));
    expect(feed.prefetchAllowed, isFalse);
    feed.desktop = true;
    for (var i = 0; i < 3; i++) {
      await tester.pump(const Duration(milliseconds: 100));
    }
    expect(feed.prefetchAllowed, isTrue);
    await tester.tap(find.byTooltip('暂停接收'));
    await tester.pump();
    expect(feed.prefetchAllowed, isFalse);
    await tester.pumpWidget(const SizedBox.shrink());
  });

  test('mode catalog validates the server and picks an actual mode', () {
    final info = {
      'current': [1920, 1080],
      'original': [1920, 1080],
      'pixels': [3840, 2160],
      'modes': [
        [1280, 720],
        [1920, 1080],
        [1280, 720],
      ],
    };
    final display = DisplayModes.parse(info)!;
    expect(display.output, DisplayOutput.system);
    for (final output in DisplayOutput.values) {
      expect(
        DisplayModes.parse({...info, 'output': output.name})!.output,
        output,
      );
    }
    expect(
      DisplayModes.parse({...info, 'output': 'unknown'})!.output,
      DisplayOutput.system,
    );
    expect(display.modes.length, 2);
    expect(display.closest(const Size(1366, 768)), (1280, 720));
    expect(display.pixels, (3840, 2160));
    expect(
      DisplayModes.parse({
        ...info,
        'modes': [
          [0, 720],
        ],
      }),
      isNull,
    );
  });
  testWidgets(
    'resolution menu keeps quality per viewer and requires control before changing desktop',
    (tester) async {
      final feed = _Feed()
        ..desktop = true
        ..control = false
        ..ack = true
        ..modes = const DisplayModes(
          (1920, 1080),
          (1920, 1080),
          (1920, 1080),
          [(1920, 1080), (1280, 720)],
        );
      await tester.binding.setSurfaceSize(const Size(1060, 850));
      addTearDown(() => tester.binding.setSurfaceSize(null));
      await tester.pumpWidget(
        MaterialApp(home: PilotViewer(createClient: () => feed)),
      );
      Future<void> settle() async {
        await tester.pump();
        await tester.pump(const Duration(milliseconds: 400));
        await tester.pump(const Duration(milliseconds: 80));
      }

      await settle();
      await tester.tap(find.byTooltip('分辨率'));
      await settle();
      expect(find.textContaining('请先启用控制'), findsOneWidget);
      feed.buffered = true;
      await tester.tap(find.text('720p'));
      await settle();
      expect(feed.bufferedReads, 1);
      expect(feed.receivedQuality, 720);
      expect(feed.events, isEmpty);
      feed.control = true;
      await settle();
      await tester.tap(find.text('启用控制'));
      await settle();
      await tester.tap(find.byTooltip('分辨率'));
      await settle();
      await tester.tap(find.text('1280 × 720').last);
      await settle();
      expect(feed.events.single, {
        'kind': 'resolution',
        'width': 1280,
        'height': 720,
      });
      feed.modes = const DisplayModes(
        (1280, 720),
        (1920, 1080),
        (1280, 720),
        [(1920, 1080), (1280, 720)],
      );
      await settle();
      await tester.tap(find.byTooltip('分辨率'));
      await settle();
      await tester.tap(find.text('恢复原分辨率'));
      await settle();
      expect(feed.events.last, {'kind': 'resolution', 'restore': true});
      expect(feed.events, hasLength(2));
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets(
    'single headless mode offers no fake system resolutions on compact windows',
    (tester) async {
      final feed = _Feed()
        ..desktop = true
        ..ime = true
        ..modes = const DisplayModes(
          (1920, 1080),
          (1920, 1080),
          (1920, 1080),
          [(1920, 1080)],
          output: DisplayOutput.headless,
        );
      await tester.binding.setSurfaceSize(const Size(375, 740));
      addTearDown(() => tester.binding.setSurfaceSize(null));
      await tester.pumpWidget(
        MaterialApp(home: PilotViewer(createClient: () => feed)),
      );
      await tester.pump(const Duration(milliseconds: 60));
      await tester.tap(find.byTooltip('分辨率'));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 400));
      expect(find.textContaining('无头显示器'), findsOneWidget);
      expect(find.text('系统仅提供此模式'), findsOneWidget);
      expect(find.text('匹配本机屏幕'), findsNothing);
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets(
    'Native viewers receive new remote copies only with a live grant',
    (tester) async {
      final feed = _Feed()
        ..desktop = true
        ..instant = true
        ..ime = true
        ..copyOut = true
        ..ack = true;
      final writes = <String>[];
      final messenger = tester.binding.defaultBinaryMessenger;
      messenger.setMockMethodCallHandler(SystemChannels.platform, (call) async {
        if (call.method == 'Clipboard.setData') {
          writes.add(call.arguments['text'] as String);
        }
        return null;
      });
      addTearDown(
        () => messenger.setMockMethodCallHandler(SystemChannels.platform, null),
      );
      await tester.binding.setSurfaceSize(const Size(1024, 768));
      addTearDown(() => tester.binding.setSurfaceSize(null));
      await tester.pumpWidget(
        MaterialApp(home: PilotViewer(createClient: () => feed)),
      );
      Future<void> tick() => tester.pump(const Duration(milliseconds: 70));
      await tick();
      expect(find.text('退出控制'), findsOneWidget);
      await tick();
      for (final mod in [
        LogicalKeyboardKey.controlLeft,
        LogicalKeyboardKey.metaLeft,
      ]) {
        await tester.sendKeyDownEvent(mod);
        await tester.sendKeyEvent(LogicalKeyboardKey.keyC);
        await tester.sendKeyUpEvent(mod);
        await tick();
      }
      expect(
        feed.events.where((e) => e['kind'] == 'shortcut' && e['key'] == 'c'),
        hasLength(2),
      );
      expect(feed.following, isTrue);
      feed.copied = '中文🙂';
      await tick();
      expect(writes, ['中文🙂']);
      for (final link in [
        'pilot+tls://test',
        'https://test/#web=link',
        '邀请 pilot+relay://test',
      ]) {
        feed.copied = link;
        await tick();
        expect(writes.removeLast(), link);
      }
      await tester.tap(find.byTooltip('暂停接收远端复制的文本'));
      feed.copied = 'paused';
      await tick();
      expect(feed.following, isFalse);
      await tester.tap(find.byTooltip('接收远端复制的文本'));
      feed.control = false;
      feed.copied = 'read-only';
      await tick();
      expect(writes, ['中文🙂']);
      await tester.pumpWidget(const SizedBox.shrink());
    },
    variant: TargetPlatformVariant({
      TargetPlatform.windows,
      TargetPlatform.macOS,
      TargetPlatform.linux,
    }),
  );
  testWidgets(
    'Focus restores control only for the same authorized view',
    (tester) async {
      final feed = _Feed()
        ..desktop = true
        ..instant = true;
      await tester.binding.setSurfaceSize(const Size(1024, 768));
      addTearDown(() => tester.binding.setSurfaceSize(null));
      await tester.pumpWidget(
        MaterialApp(home: PilotViewer(createClient: () => feed)),
      );
      await tester.pump(const Duration(milliseconds: 50));
      expect(find.text('退出控制'), findsOneWidget);
      await tester.pump();
      Future<void> change(AppLifecycleState state) async {
        tester.binding.handleAppLifecycleStateChanged(state);
        await tester.pump(const Duration(milliseconds: 60));
      }

      expect(find.text('退出控制'), findsOneWidget);
      await change(AppLifecycleState.inactive);
      await change(AppLifecycleState.hidden);
      expect(find.text('启用控制'), findsOneWidget);
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await change(AppLifecycleState.inactive);
      await change(AppLifecycleState.resumed);
      await tester.pump();
      expect(find.text('退出控制'), findsOneWidget);
      expect(feed.events, isEmpty);
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pump(const Duration(milliseconds: 60));
      expect(feed.events, isNotEmpty);
      await change(AppLifecycleState.inactive);
      feed.control = false;
      await change(AppLifecycleState.hidden);
      feed.control = true;
      await change(AppLifecycleState.inactive);
      await change(AppLifecycleState.resumed);
      expect(find.text('启用控制'), findsOneWidget);
      await tester.pumpWidget(const SizedBox.shrink());
    },
    variant: TargetPlatformVariant(<TargetPlatform>{
      TargetPlatform.windows,
      TargetPlatform.macOS,
    }),
  );

  test('delayed local paste respects order and disarm', () async {
    final result = Completer<String?>();
    final q = RemoteInput(readPaste: () => result.future)
      ..desktop = true
      ..enabled = true
      ..pasteText = true;
    q.shortcut('v');
    q.shortcut('a');
    expect(q.drain(), isEmpty);
    result.complete('中文🙂');
    await result.future;
    expect(q.drain(), [
      {'kind': 'pasteText', 'text': '中文🙂'},
    ]);
    expect(q.drain().single['key'], 'a');
    q.shortcut('v');
    q.disarm();
    await Future<void>.delayed(Duration.zero);
    expect(q.drain(), isEmpty);
  });
  testWidgets('Ctrl V sends local text once only on explicit support', (
    tester,
  ) async {
    final feed = _Feed()
      ..desktop = true
      ..pasteText = true
      ..ack = true;
    var reads = 0;
    final messenger = tester.binding.defaultBinaryMessenger;
    messenger.setMockMethodCallHandler(SystemChannels.platform, (method) async {
      if (method.method == 'Clipboard.getData') {
        reads++;
        return {'text': '测试\n🙂'};
      }
      return null;
    });
    addTearDown(
      () => messenger.setMockMethodCallHandler(SystemChannels.platform, null),
    );
    await tester.pumpWidget(
      MaterialApp(home: PilotViewer(createClient: () => feed)),
    );
    await tester.pump(const Duration(milliseconds: 70));
    Future<void> press(LogicalKeyboardKey key) async {
      await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
      await tester.sendKeyEvent(key);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
      await tester.pump(const Duration(milliseconds: 70));
    }

    await press(LogicalKeyboardKey.keyV);
    expect(feed.events.single, {'kind': 'pasteText', 'text': '测试\n🙂'});
    await press(LogicalKeyboardKey.keyC);
    await press(LogicalKeyboardKey.keyV);
    expect(feed.events.last, {'kind': 'shortcut', 'key': 'v'});
    expect(reads, 1);
    await tester.pumpWidget(const SizedBox.shrink());
  });
  test('clipboard size limits and invitation support', () {
    expect(validClipText('😃' * 262144), isTrue);
    for (final text in ['', '😃' * 262144 + 'a', 'a\u0000b']) {
      expect(validClipText(text), isFalse);
    }
    for (final text in [
      'PILOT+TLS://host',
      'pilot://test',
      'https://test/#web=link',
    ]) {
      expect(validClipText(text), isTrue);
    }
  });
  testWidgets('clipboard actions require arming, user copy, and never replay', (
    tester,
  ) async {
    final feed = _Feed()
      ..desktop = true
      ..clipboard = true
      ..ack = true;
    final writes = <String>[];
    final messenger = tester.binding.defaultBinaryMessenger;
    messenger.setMockMethodCallHandler(SystemChannels.platform, (method) async {
      if (method.method == 'Clipboard.getData') return {'text': '你好'};
      if (method.method == 'Clipboard.setData') {
        writes.add(method.arguments['text']);
      }
      return null;
    });
    addTearDown(
      () => messenger.setMockMethodCallHandler(SystemChannels.platform, null),
    );
    await tester.binding.setSurfaceSize(const Size(1024, 768));
    addTearDown(() => tester.binding.setSurfaceSize(null));
    await tester.pumpWidget(
      MaterialApp(home: PilotViewer(createClient: () => feed)),
    );
    await tester.pump(const Duration(milliseconds: 50));
    final menu = find.byTooltip('传输剪贴板文本');
    expect(menu, findsOneWidget);
    await tester.tap(find.text('退出控制'));
    await tester.pump();
    expect(menu, findsNothing);
    await tester.tap(find.text('启用控制'));
    await tester.pump();
    Future<void> select(String item) async {
      await tester.tap(menu);
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 400));
      await tester.tap(find.text(item));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 400));
      await tester.pump(const Duration(milliseconds: 400));
    }

    await select('获取远端剪贴板文本');
    expect(writes, isEmpty);
    await tester.tap(find.byTooltip('复制到本机剪贴板'));
    await tester.pump();
    expect(writes, ['remote']);
    await select('发送本机文本到远端剪贴板');
    expect(feed.events, [
      {'kind': 'clipRead'},
      {'kind': 'clipWrite', 'text': '你好'},
    ]);
    await select('获取远端剪贴板文本');
    expect(find.byTooltip('复制到本机剪贴板'), findsOneWidget);
    await tester.pump(const Duration(seconds: 21));
    expect(find.byTooltip('复制到本机剪贴板'), findsNothing);
    expect(menu, findsOneWidget);
    expect(writes, ['remote']);
    await select('获取远端剪贴板文本');
    feed.clipboard = false;
    await tester.pump(const Duration(milliseconds: 50));
    expect(find.byTooltip('复制到本机剪贴板'), findsNothing);
    expect(writes, ['remote']);
    expect(menu, findsNothing);
    await tester.pumpWidget(const SizedBox.shrink());
  });

  testWidgets('Read-only audio is opt-in and stays muted after pausing', (
    tester,
  ) async {
    final feed = _Feed()
      ..desktop = true
      ..control = false
      ..audio = true;
    await tester.binding.setSurfaceSize(const Size(340, 600));
    addTearDown(() => tester.binding.setSurfaceSize(null));
    await tester.pumpWidget(
      MaterialApp(home: PilotViewer(createClient: () => feed)),
    );
    await tester.pump(const Duration(milliseconds: 50));
    expect(feed.starts, 0);
    await tester.tap(find.byTooltip('播放远端声音'));
    await tester.pump();
    expect(feed.starts, 1);
    expect(find.byTooltip('静音'), findsOneWidget);
    await tester.tap(find.byTooltip('暂停接收'));
    await tester.pump();
    expect(feed.stops, 1);
    await tester.tap(find.byTooltip('继续接收'));
    await tester.pump(const Duration(milliseconds: 50));
    expect(find.byTooltip('播放远端声音'), findsOneWidget);
    feed.audio = false;
    await tester.pump(const Duration(milliseconds: 50));
    expect(find.byTooltip('播放远端声音'), findsNothing);
    await tester.pumpWidget(const SizedBox.shrink());
  });

  for (final windows in [false, true]) {
    final platform = windows ? 'Win' : 'Mac';
    testWidgets(
      '$platform IME receives physical pinyin, selection and switch keys',
      (tester) async {
        final feed = _Feed()
          ..desktop = true
          ..instant = true
          ..ime = true
          ..winIme = windows;
        await tester.binding.setSurfaceSize(const Size(1024, 768));
        addTearDown(() => tester.binding.setSurfaceSize(null));
        await tester.pumpWidget(
          MaterialApp(home: PilotViewer(createClient: () => feed)),
        );
        await tester.pump(const Duration(milliseconds: 50));
        expect(find.text('退出控制'), findsOneWidget);
        await tester.pump();
        expect(find.text('$platform 输入法'), findsOneWidget);
        for (final key in [
          LogicalKeyboardKey.keyN,
          LogicalKeyboardKey.keyI,
          LogicalKeyboardKey.keyH,
          LogicalKeyboardKey.keyA,
          LogicalKeyboardKey.keyO,
          LogicalKeyboardKey.space,
          LogicalKeyboardKey.digit1,
          LogicalKeyboardKey.backspace,
        ]) {
          await tester.sendKeyEvent(key);
        }
        await tester.pump(const Duration(milliseconds: 25));
        expect(feed.events.map((e) => e['usage']), [
          17,
          12,
          11,
          4,
          18,
          44,
          30,
          42,
        ]);
        expect(feed.events.every((e) => e['kind'] == 'physical'), isTrue);
        await tester.sendKeyEvent(LogicalKeyboardKey.f4);
        await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
        await tester.sendKeyEvent(LogicalKeyboardKey.space);
        await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
        await tester.tap(
          find.byTooltip(
            windows ? '切换 Windows 输入法 (F4)，轻按 Shift 切换中英文' : '切换 Mac 输入法 (F4)',
          ),
        );
        await tester.pump(const Duration(milliseconds: 25));
        expect(feed.events.skip(8).map((e) => e['kind']), [
          'switchIme',
          'switchIme',
          'switchIme',
        ]);
        feed.events.clear();
        await tester.sendKeyEvent(LogicalKeyboardKey.shiftLeft);
        await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
        await tester.sendKeyEvent(LogicalKeyboardKey.keyA);
        await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
        await tester.pump(const Duration(milliseconds: 50));
        expect(feed.events, [
          if (windows) {'kind': 'toggleIme'},
          {'kind': 'physical', 'usage': 4, 'shift': true},
        ]);
        await tester.tap(find.text('$platform 输入法'));
        await tester.pump();
        await tester.sendKeyEvent(LogicalKeyboardKey.keyA, character: 'a');
        await tester.pump(const Duration(milliseconds: 25));
        expect(feed.events.last, {'kind': 'text', 'text': 'a'});
        await tester.pumpWidget(const SizedBox.shrink());
      },
    );
  }
  testWidgets(
    'No replay of pending taps, no double submission, bounded input batches',
    (tester) async {
      final input = RemoteInput();
      const p = Offset(7, 9);
      input.click(p);
      expect(input.drain(), isEmpty);
      input.enabled = true;
      input.click(p);
      input.click(p);
      await tester.pump(const Duration(milliseconds: 400));
      expect(input.drain(), [
        {'kind': 'click', 'button': 'left', 'x': 7, 'y': 9, 'count': 2},
      ]);
      input.click(p, right: true);
      for (var i = 0; i < 9; i++) {
        input.scroll(p, -700);
      }
      final batch = input.drain();
      expect(batch.length, 8);
      expect(batch.first['button'], 'right');
      expect(batch.last['dy'], -600);
      input.click(p);
      input.disarm();
      await tester.pump(const Duration(milliseconds: 400));
      expect(input.drain(), isEmpty);
      input.enabled = true;
      final focus = FocusNode();
      addTearDown(focus.dispose);
      for (var i = 0; i < 11; i++) {
        input.key(
          focus,
          const KeyDownEvent(
            physicalKey: PhysicalKeyboardKey.keyA,
            logicalKey: LogicalKeyboardKey.keyA,
            timeStamp: Duration.zero,
            character: '山',
          ),
        );
      }
      final words = input.drain();
      expect(words.length, 2);
      expect(utf8.encode(words.first['text'] as String).length, 30);
    },
  );
  testWidgets(
    'Explicit read-only blocks input and a window reconnect requires confirmation',
    (tester) async {
      final feed = _Feed();
      await tester.binding.setSurfaceSize(const Size(1024, 768));
      addTearDown(() => tester.binding.setSurfaceSize(null));
      await tester.pumpWidget(
        MaterialApp(home: PilotViewer(createClient: () => feed)),
      );
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 50));
      // 56 px toolbar + 672 px viewport + 40 px footer. Image scale is 2.24.
      const center = Offset(512, 392);
      await tester.tap(find.text('退出控制'));
      await tester.pump();
      await tester.tapAt(center);
      await tester.pump(const Duration(milliseconds: 400));
      expect(feed.events, isEmpty);
      await tester.tap(find.text('启用控制'));
      await tester.pump();
      await tester.tapAt(const Offset(4, 392));
      await tester.tapAt(center);
      await tester.tapAt(center);
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pump(const Duration(milliseconds: 400));
      expect(feed.events, [
        {'kind': 'click', 'button': 'left', 'x': 200, 'y': 150, 'count': 2},
        {'kind': 'key', 'key': 'enter'},
      ]);
      await tester.tapAt(center);
      await tester.tap(find.byTooltip('暂停接收'));
      await tester.pump(const Duration(milliseconds: 400));
      expect(feed.events.length, 2);
      await tester.tap(find.byTooltip('继续接收'));
      await tester.pump(const Duration(milliseconds: 50));
      expect(find.text('退出控制'), findsOneWidget);
      await tester.pump();
      await tester.tapAt(center);
      feed.fail = true;
      await tester.pump(const Duration(milliseconds: 60));
      feed.fail = false;
      await tester.pump(const Duration(milliseconds: 500));
      expect(feed.events.length, 2);
      expect(find.text('启用控制'), findsOneWidget);
      await tester.tap(find.text('启用控制'));
      feed.ack = false;
      await tester.pump(const Duration(milliseconds: 50));
      expect(find.text('操作被拒绝'), findsOneWidget);
      expect(find.text('启用控制'), findsOneWidget);
      feed.control = false;
      await tester.pump(const Duration(milliseconds: 50));
      expect(find.text('只读'), findsOneWidget);
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets('Desktop drags are atomic and app switch is explicit', (
    tester,
  ) async {
    final feed = _Feed()..desktop = true;
    await tester.binding.setSurfaceSize(const Size(1024, 768));
    addTearDown(() => tester.binding.setSurfaceSize(null));
    await tester.pumpWidget(
      MaterialApp(home: PilotViewer(createClient: () => feed)),
    );
    await tester.pump(const Duration(milliseconds: 50));
    expect(find.text('整个桌面'), findsOneWidget);
    expect(find.byTooltip('切换远端应用'), findsOneWidget);
    expect(find.text('退出控制'), findsOneWidget);
    await tester.pump();
    final g = await tester.startGesture(const Offset(512, 392));
    await g.moveBy(const Offset(122, 61));
    await tester.pump(const Duration(milliseconds: 50));
    expect(feed.events, isEmpty);
    await g.up();
    await tester.pump(const Duration(milliseconds: 50));
    expect(feed.events.single, {
      'kind': 'drag',
      'x': 200,
      'y': 150,
      'toX': 254,
      'toY': 177,
    });
    await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
    await tester.sendKeyEvent(LogicalKeyboardKey.keyC);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
    await tester.tap(find.byTooltip('切换远端应用'));
    await tester.pump(const Duration(milliseconds: 50));
    expect(feed.events.skip(1), [
      {'kind': 'shortcut', 'key': 'c'},
      {'kind': 'shortcut', 'key': 'tab'},
    ]);
    await tester.pumpWidget(const SizedBox.shrink());
  });
  testWidgets('Hover coalesces and does not break double clicks', (
    tester,
  ) async {
    final q = RemoteInput()..enabled = true;
    q.move(Offset.zero);
    q.shortcut('w');
    expect(q.drain(), isEmpty);
    q.desktop = true;
    q.move(Offset.zero);
    q.move(const Offset(11, 22));
    expect(q.drain(), [
      {'kind': 'move', 'x': 11, 'y': 22},
    ]);
    q.click(Offset.zero);
    q.move(const Offset(1, 0));
    q.click(const Offset(1, 0));
    expect(q.drain().single['count'], 2);
    q.disarm();
  });
  testWidgets(
    'drag and release cross a stalled frame over the independent socket',
    (tester) async {
      final feed = _Feed()
        ..desktop = true
        ..instant = true
        ..lane = true;
      await tester.binding.setSurfaceSize(const Size(1024, 768));
      addTearDown(() => tester.binding.setSurfaceSize(null));
      await tester.pumpWidget(
        MaterialApp(home: PilotViewer(createClient: () => feed)),
      );
      await tester.pump(const Duration(milliseconds: 50));
      expect(find.text('退出控制'), findsOneWidget);
      await tester.pump();
      final shown = feed.seq;
      feed.videoGate = Completer<void>();
      await tester.pump(const Duration(milliseconds: 80));
      final held = await tester.startGesture(const Offset(512, 392));
      await held.moveBy(const Offset(42, 0));
      await tester.pump();
      expect(feed.sent.map((e) => e['kind']), ['down', 'dragMove']);
      await tester.tap(find.byTooltip('暂停接收'), pointer: 42);
      await tester.pump();
      expect(feed.sent.last['kind'], 'up');
      expect(feed.seq, shown);
      expect(feed.events, isEmpty);
      await held.up();
      feed.videoGate!.complete();
      await tester.pump();
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );
  testWidgets(
    'input bypasses stalled frames and never retries an unconfirmed click',
    (tester) async {
      final feed = _Feed()
        ..desktop = true
        ..instant = true
        ..lane = true;
      await tester.binding.setSurfaceSize(const Size(1024, 768));
      addTearDown(() => tester.binding.setSurfaceSize(null));
      await tester.pumpWidget(
        MaterialApp(home: PilotViewer(createClient: () => feed)),
      );
      await tester.pump(const Duration(milliseconds: 50));
      expect(find.text('退出控制'), findsOneWidget);
      await tester.pump();
      final shown = feed.seq;
      feed.videoGate = Completer<void>();
      feed.inputGate = Completer<void>();
      await tester.pump(const Duration(milliseconds: 80));
      await tester.tapAt(const Offset(512, 392));
      await tester.pump();
      await tester.tapAt(const Offset(602, 392));
      await tester.pump();
      expect(feed.sent, hasLength(1));
      expect(feed.seq, shown);
      final first = feed.inputGate!;
      feed.inputGate = Completer<void>();
      first.complete();
      await tester.pump();
      expect(feed.sent, hasLength(2));
      expect(feed.seq, shown);
      feed.inputGate!.completeError(StateError('input_rejected'));
      await tester.pump();
      feed.videoGate!.complete();
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 100));
      expect(feed.events, isEmpty);
      expect(feed.sent, hasLength(2));
      expect(find.text('启用控制'), findsOneWidget);
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );
  testWidgets(
    'Instant desktop wakes polling, sends each click once and streams drag',
    (tester) async {
      final feed = _Feed()
        ..desktop = true
        ..instant = true;
      await tester.binding.setSurfaceSize(const Size(1024, 768));
      addTearDown(() => tester.binding.setSurfaceSize(null));
      await tester.pumpWidget(
        MaterialApp(home: PilotViewer(createClient: () => feed)),
      );
      await tester.pump(const Duration(milliseconds: 50));
      expect(find.text('退出控制'), findsOneWidget);
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 50));
      // 56 px toolbar + 672 px viewport + 40 px footer. Image scale is 2.24.
      const center = Offset(512, 392);
      await tester.tapAt(center);
      await tester.pump(Duration.zero);
      expect(feed.events.single, {
        'kind': 'click',
        'button': 'left',
        'count': 1,
        'x': 200,
        'y': 150,
      });
      await tester.tapAt(center);
      await tester.pump(Duration.zero);
      expect(feed.events.last, {'kind': 'second', 'x': 200, 'y': 150});
      expect(feed.events, hasLength(2));
      final g = await tester.startGesture(center);
      await g.moveBy(const Offset(1, 0));
      await tester.pump(Duration.zero);
      expect(feed.events, hasLength(2));
      await g.moveBy(const Offset(30, 0));
      await g.moveBy(const Offset(91, 61));
      await tester.pump(Duration.zero);
      expect(feed.events.skip(2), [
        {'kind': 'down', 'x': 200, 'y': 150},
        {'kind': 'dragMove', 'x': 254, 'y': 177},
      ]);
      await tester.pump(const Duration(milliseconds: 400));
      expect(feed.events, hasLength(5));
      expect(feed.events.last, feed.events[3]);
      await g.moveTo(const Offset(-70, 392));
      await g.up();
      await tester.pump(Duration.zero);
      expect(feed.events.last, {'kind': 'up', 'x': 0, 'y': 150});
      final cancel = await tester.startGesture(center);
      await cancel.moveBy(const Offset(122, 61));
      await cancel.cancel();
      await tester.pump(Duration.zero);
      expect(feed.events.last, {'kind': 'up', 'x': 254, 'y': 177});
      final held = await tester.startGesture(center);
      await held.moveBy(const Offset(122, 61));
      await tester.pump(Duration.zero);
      expect(feed.events.last['kind'], 'dragMove');
      await tester.tap(find.byTooltip('暂停接收'), pointer: 42);
      await tester.pump(const Duration(milliseconds: 500));
      expect(feed.events.last['kind'], 'up');
      final end = feed.seq;
      await held.up();
      await tester.pump(const Duration(milliseconds: 500));
      expect(feed.seq, end);
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );
  testWidgets('Disarm only releases an already transmitted down', (
    tester,
  ) async {
    final q = RemoteInput()
      ..enabled = true
      ..desktop = true
      ..instant = true;
    q.press(1, Offset.zero);
    expect(q.dragging, isFalse);
    q.motion(1, const Offset(10, 10));
    expect(q.dragging, isTrue);
    q.disarm(release: true);
    expect(q.dragging, isFalse);
    expect(q.drain(), isEmpty);
    q.enabled = true;
    q.press(1, Offset.zero);
    q.motion(1, const Offset(10, 10));
    expect(q.drain(), hasLength(2));
    q.motion(1, const Offset(12, 12));
    q.disarm(release: true);
    expect(q.drain(), [
      {'kind': 'up', 'x': 10, 'y': 10},
    ]);
    await tester.pump(const Duration(seconds: 1));
    expect(q.drain(), isEmpty);
  });
}
