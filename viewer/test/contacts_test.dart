import 'dart:convert';
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:pilot_viewer/connection_home.dart';
import 'package:pilot_viewer/connections.dart';
import 'package:pilot_viewer/contacts.dart';
import 'package:pilot_viewer/contact_widgets.dart';
import 'package:pilot_viewer/pilot_theme.dart';

void main() {
  const target = '192.168.0.117:21128', relay = '123456789';
  late Directory home;
  late Connections recent;
  setUp(() {
    home = Directory.systemTemp.createTempSync();
    recent = Connections(File('${home.path}/hosts.json'));
  });
  tearDown(() => home.deleteSync(recursive: true));

  test(
    'saved endpoints are independent from invitations and recent eviction',
    () {
      final first = 'pilot+tls://$target#${'a' * 64}.${'b' * 64}';
      recent.remember(first);
      expect(
        recent.contacts.save(
          target,
          const Contact(alias: '客厅', group: '家', favorite: true),
        ),
        isTrue,
      );
      expect(
        recent.contacts.save(
          '192.168.0.117:21118',
          const Contact(alias: '客厅2'),
        ),
        isTrue,
      );
      expect(recent.contacts.save(relay, const Contact(alias: '工作站')), isTrue);
      final book = recent.contacts.file!;
      expect(book.readAsStringSync(), isNot(contains('a' * 64)));
      for (var i = 0; i < 6; i++) {
        final removed = recent.remember(
          'pilot+tls://10.0.0.1:${10000 + i}#${'a' * 64}.${'b' * 64}',
        );
        expect(removed, i == 5 ? target : null);
      }
      expect(recent.invite(target), isNull);
      final reloaded = Connections(recent.file)..load();
      expect(reloaded.hosts, hasLength(6));
      expect(reloaded.contacts[target]?.alias, '客厅');
      expect(reloaded.contacts[target]?.favorite, isTrue);
      expect(reloaded.contacts.groups, ['家']);
      expect(reloaded.contacts[relay]?.alias, '工作站');
      expect(reloaded.contacts['192.168.0.117:21118']?.alias, '客厅2');
      expect(reloaded.forget(target), isTrue);
      expect(jsonDecode(book.readAsStringSync()), isNot(contains(target)));
    },
  );
  test('unsafe targets and invitation-shaped notes never persist', () {
    final book = recent.contacts;
    for (final key in [
      '127.0.0.1',
      '1.2.3.4:21118',
      '192.168.0.117:0',
      '192.168.0.117:65536',
      'pilot+tls://$target#secret',
    ]) {
      expect(book.save(key, const Contact()), isFalse);
    }
    expect(
      book.save(target, const Contact(alias: 'pilot+relay://123456789#secret')),
      isFalse,
    );
    expect(book.save(target, const Contact(group: 'a\nb')), isFalse);
    expect(book.file!.existsSync(), isFalse);
    book.file!.writeAsStringSync('{"bad":');
    recent.load();
    expect(book.hosts, isEmpty);
    final unwritable = ContactBook(File('${book.file!.path}/child'));
    expect(unwritable.save(target, const Contact()), isFalse);
    expect(unwritable.hosts, isEmpty);
  });
  test('status only invokes a selected direct endpoint', () async {
    final calls = <String>[];
    Future<String> probe(String s) async {
      calls.add(s);
      return 'ignored';
    }

    for (final id in [
      relay,
      '1.2.3.4:21118',
      '192.168.0.117',
      'pilot+tls://$target#secret',
    ]) {
      expect(await contactAvailable(id, probe: probe), isFalse);
    }
    expect(await contactAvailable(target, probe: probe), isTrue);
    expect(calls, [target]);
    expect(
      await contactAvailable(
        target,
        probe: (_) async => throw StateError('offline'),
      ),
      isFalse,
    );
  });
  testWidgets('status is user initiated, unverified and expires', (t) async {
    var calls = 0;
    await t.pumpWidget(
      MaterialApp(
        home: Material(
          child: ContactStatus(
            host: target,
            check: (_) async {
              calls++;
              return true;
            },
          ),
        ),
      ),
    );
    expect(calls, 0);
    await t.tap(find.text('检查状态'));
    await t.pumpAndSettle();
    expect(find.text('可达 · 未验证'), findsOneWidget);
    expect(calls, 1);
    await t.pump(const Duration(seconds: 31));
    expect(find.text('检查状态'), findsOneWidget);
    expect(calls, 1);
  });
  testWidgets('contact edit, favorite, filters, add, and canonical selection', (
    t,
  ) async {
    final address = TextEditingController();
    final focus = FocusNode();
    addTearDown(address.dispose);
    addTearDown(focus.dispose);
    addTearDown(() => t.binding.setSurfaceSize(null));
    await t.binding.setSurfaceSize(const Size(1100, 780));
    String? selected;
    await t.pumpWidget(
      MaterialApp(
        theme: pilotTheme,
        home: Scaffold(
          body: ConnectionHome(
            machine: 'Desk',
            active: false,
            deviceId: null,
            address: address,
            fieldFocus: focus,
            expectedHost: null,
            onDeselect: () {},
            onConnect: () {},
            hosts: const [target, relay],
            contacts: recent.contacts,
            canResume: (_) => false,
            onSelect: (v) => selected = v,
            onRemove: (_) {},
          ),
        ),
      ),
    );
    Future<void> tap(Finder finder) async {
      await t.ensureVisible(finder);
      await t.pumpAndSettle();
      await t.tap(finder);
      await t.pumpAndSettle();
    }

    await tap(find.byTooltip('编辑设备').first);
    final fields = find.descendant(
      of: find.byType(ContactEditor),
      matching: find.byType(TextField),
    );
    await t.enterText(fields.first, '办公室电脑');
    await t.enterText(fields.last, '办公');
    await tap(find.text('保存'));
    await tap(find.byTooltip('收藏设备').first);
    expect(recent.contacts[target]?.favorite, isTrue);
    await tap(find.byType(FilterChip));
    expect(find.text('中继 · 状态未知'), findsNothing);
    await tap(find.text('办公室电脑'));
    expect(selected, target);
    await tap(find.byType(FilterChip));
    expect(find.text('中继 · 状态未知'), findsOneWidget);
    await tap(find.byTooltip('按分组筛选'));
    await tap(find.text('办公').last);
    expect(find.text('中继 · 状态未知'), findsNothing);
    await tap(find.byTooltip('添加设备'));
    await t.enterText(fields.first, '10.0.0.8');
    await tap(find.text('保存'));
    expect(find.text('10.0.0.8:21118'), findsOneWidget);
    for (final size in [const Size(740, 450), const Size(320, 480)]) {
      await t.binding.setSurfaceSize(size);
      await t.pumpAndSettle();
      expect(t.takeException(), isNull);
    }
  });
}
