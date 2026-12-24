import 'dart:async';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:pilot_viewer/local_assistant.dart';
import 'package:pilot_viewer/pilot_theme.dart';

class FakeAssistant extends AssistantClient {
  final requests = <AssistantData>[];
  final result = Completer<AssistantData>();
  bool cancelled = false;
  @override
  void cancel() {
    cancelled = true;
  }

  @override
  Future<AssistantData> run([AssistantData? req]) async {
    const w = {'title': 'Demo', 'pid': -5, 'xid': 9, 'fits': true};
    if (req == null) {
      return {
        'ok': true,
        'windows': [w],
      };
    }
    requests.add(req);
    if (req.containsKey('preview')) return result.future;
    return {
      'ok': true,
      'window': w,
      'actions': [
        {'op': 'set_text', 'name': '城市', 'value': '深圳'},
      ],
      'preview': 'test',
    };
  }
}

Future<FakeAssistant> preview(WidgetTester t) async {
  final client = FakeAssistant();
  await t.pumpWidget(
    MaterialApp(
      theme: pilotTheme,
      home: Scaffold(body: LocalAssistant(createClient: () => client)),
    ),
  );
  await t.pumpAndSettle();
  await t.tap(find.byType(DropdownButton<AssistantData>));
  await t.pumpAndSettle();
  await t.tap(find.text('Demo · #9').last);
  await t.pumpAndSettle();
  await t.enterText(find.byType(TextField), '把城市填成深圳');
  await t.pumpAndSettle();
  await t.tap(find.text('预览步骤'));
  await t.pumpAndSettle();
  expect(find.text('填写「城市」为「深圳」'), findsOneWidget);
  expect(client.requests.single, {'window': 9, 'text': '把城市填成深圳'});
  return client;
}

void main() {
  testWidgets('editing invalidates preview', (t) async {
    await preview(t);
    await t.enterText(find.byType(TextField), '把城市填成广州');
    await t.pump();
    expect(find.text('确认执行'), findsNothing);
  });
  testWidgets('dictated stop cancels pending execution', (t) async {
    final c = await preview(t);
    await t.tap(find.text('确认执行'));
    await t.pump();
    await t.enterText(find.byType(TextField).last, '停止。');
    await t.pump(const Duration(seconds: 4));
    expect(c.requests, hasLength(1));
    expect(find.text('已取消，未执行。'), findsOneWidget);
  });
  testWidgets('escape stops active request, ignores late response', (t) async {
    final c = await preview(t);
    await t.tap(find.text('确认执行'));
    await t.pump();
    await t.pump(const Duration(seconds: 3));
    expect(c.requests.last['preview'], 'test');
    await t.sendKeyEvent(LogicalKeyboardKey.escape);
    await t.pump();
    expect(c.cancelled, true);
    c.result.complete({'ok': true, 'acknowledged': 1});
    await t.pumpAndSettle();
    expect(find.textContaining('已请求停止'), findsOneWidget);
  });
}
