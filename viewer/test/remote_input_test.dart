import 'dart:convert';
import 'dart:ui' as ui;
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:pilot_viewer/client.dart';
import 'package:pilot_viewer/main.dart';
import 'package:pilot_viewer/remote_input.dart';

class _Feed extends PilotClient {
  final events = <PilotEvent>[];
  int seq = 0;
  bool control = true, fail = false;
  bool? ack;
  bool copyOut = false, following = false;
  String? copied;
  @override
  set followCopies(bool value) => following = value;
  bool audio = false, clipboard = false;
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

  bool desktop = false, instant = false, ime = false;
  @override
  Future<PilotFrame> next({List<PilotEvent> input = const []}) async {
    events.addAll(input);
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
      copyOut: copyOut,
      copied: text,
      audio: audio,
      clipboard: clipboard,
      clipText: input.firstOrNull?['kind'] == 'clipRead' ? 'remote' : null,
      control: control,
      desktop: desktop,
      instant: instant,
      ime: ime,
      inputOk: ack,
    );
  }
}

void main() {
  testWidgets(
    'Windows sends Ctrl+C and Meta+C and receives new Mac copies',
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
      await tester.tap(find.text('启用控制'));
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
      await tester.tap(find.byTooltip('暂停接收 Mac 复制的文本'));
      feed.copied = 'paused';
      await tick();
      expect(feed.following, isFalse);
      await tester.tap(find.byTooltip('接收 Mac 复制的文本'));
      feed.control = false;
      feed.copied = 'read-only';
      await tick();
      expect(writes, ['中文🙂']);
      await tester.pumpWidget(const SizedBox.shrink());
    },
    variant: TargetPlatformVariant.only(TargetPlatform.windows),
  );
  testWidgets(
    'Windows restores control only for the same authorized view',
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
      await tester.tap(find.text('启用控制'));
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
    variant: TargetPlatformVariant.only(TargetPlatform.windows),
  );

  test('clipboard safety limits and invitation protection', () {
    expect(validClipText('😃' * 512), isTrue);
    for (final text in [
      '',
      '😃' * 513,
      'a\u0000b',
      'PILOT+TLS://host',
      'pilot://test',
      'https://test/#web=link',
    ]) {
      expect(validClipText(text), isFalse);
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

  testWidgets('Mac IME receives physical pinyin, selection and switch keys', (
    tester,
  ) async {
    final feed = _Feed()
      ..desktop = true
      ..instant = true
      ..ime = true;
    await tester.binding.setSurfaceSize(const Size(1024, 768));
    addTearDown(() => tester.binding.setSurfaceSize(null));
    await tester.pumpWidget(
      MaterialApp(home: PilotViewer(createClient: () => feed)),
    );
    await tester.pump(const Duration(milliseconds: 50));
    await tester.tap(find.text('启用控制'));
    await tester.pump();
    expect(find.text('Mac 输入法'), findsOneWidget);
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
    expect(feed.events.map((e) => e['usage']), [17, 12, 11, 4, 18, 44, 30, 42]);
    expect(feed.events.every((e) => e['kind'] == 'physical'), isTrue);
    await tester.sendKeyEvent(LogicalKeyboardKey.f4);
    await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
    await tester.sendKeyEvent(LogicalKeyboardKey.space);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
    await tester.tap(find.byTooltip('切换 Mac 输入法 (F4)'));
    await tester.pump(const Duration(milliseconds: 25));
    expect(feed.events.skip(8).map((e) => e['kind']), [
      'switchIme',
      'switchIme',
      'switchIme',
    ]);
    await tester.tap(find.text('Mac 输入法'));
    await tester.pump();
    await tester.sendKeyEvent(LogicalKeyboardKey.keyA, character: 'a');
    await tester.pump(const Duration(milliseconds: 25));
    expect(feed.events.last, {'kind': 'text', 'text': 'a'});
    await tester.pumpWidget(const SizedBox.shrink());
  });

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
    'Control requires opt-in, maps letterboxed pixels and disarms on interruption',
    (tester) async {
      final feed = _Feed();
      await tester.binding.setSurfaceSize(const Size(1024, 768));
      addTearDown(() => tester.binding.setSurfaceSize(null));
      await tester.pumpWidget(
        MaterialApp(home: PilotViewer(createClient: () => feed)),
      );
      await tester.pump();
      // 56 px toolbar + 672 px viewport + 40 px footer. Image scale is 2.24.
      const center = Offset(512, 392);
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
      await tester.pump();
      await tester.tap(find.text('启用控制'));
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
    expect(find.byTooltip('切换远端应用'), findsNothing);
    await tester.tap(find.text('启用控制'));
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
      await tester.tap(find.text('启用控制'));
      await tester.pump();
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
    q.motion(1, const Offset(10, 10));
    q.disarm(release: true);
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
