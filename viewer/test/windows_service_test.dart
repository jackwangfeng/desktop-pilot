import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:pilot_viewer/windows_service.dart';
import 'package:pilot_viewer/share_settings.dart';
import 'package:pilot_viewer/pilot_theme.dart';

void main() {
  testWidgets(
    'service edit validates port, preserves password by default and reports rollback',
    (t) async {
      final calls = <(int, bool)>[];
      await t.pumpWidget(
        MaterialApp(
          home: Builder(
            builder: (ctx) => Scaffold(
              body: TextButton(
                onPressed: () => showDialog<BrokerResult>(
                  context: ctx,
                  builder: (_) => BrokerSettings(
                    port: 21119,
                    save: (port, rotate) async {
                      calls.add((port, rotate));
                      if (!rotate) throw StateError('30');
                      return (
                        desktop: 'running',
                        state: BrokerState.running,
                        endpoint: '192.168.0.117:31287',
                        pin: null,
                        system: false,
                      );
                    },
                  ),
                ),
                child: const Text('edit'),
              ),
            ),
          ),
        ),
      );
      await t.tap(find.text('edit'));
      await t.pumpAndSettle();
      await t.enterText(find.byType(TextField), '999');
      await t.tap(find.text('保存'));
      await t.pumpAndSettle();
      expect(calls, isEmpty);
      await t.enterText(find.byType(TextField), '31287');
      await t.tap(find.text('保存'));
      await t.pumpAndSettle();
      expect(find.textContaining('已恢复原配置'), findsOneWidget);
      await t.tap(find.text('更换永久密码'));
      await t.pumpAndSettle();
      await t.tap(find.text('保存'));
      await t.pumpAndSettle();
      expect(calls, [(31287, false), (31287, true)]);
      expect(find.byType(BrokerSettings), findsNothing);
    },
  );
  test(
    'tray quit never disables startup or falls back to another action',
    () async {
      for (final state in BrokerState.values) {
        final calls = <BrokerAction>[];
        final ok = await quitBroker(
          command: (a, ip, port, control, system) async {
            calls.add(a);
            expect(control || system, false);
            return (
              state: state,
              desktop: null,
              endpoint: null,
              pin: null,
              system: false,
            );
          },
        );
        expect(ok, state == BrokerState.stopped || state == BrokerState.absent);
        expect(calls, [BrokerAction.quit]);
      }
      await expectLater(
        quitBroker(command: (a, b, c, d, e) async => throw StateError('24')),
        throwsStateError,
      );
    },
  );

  testWidgets(
    'service address only, no stale invitation or embedded credential',
    (t) async {
      var edits = 0;
      await t.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: HostAccess(
              managed: true,
              address: '192.168.0.117:21119',
              active: true,
              info: null,
              relay: 0,
              fixed: true,
              edit: () => edits++,
              issue: (_) => fail('no new invitation'),
              servicePin: 'a' * 64,
              serviceStatus: '桌面进程运行中',
            ),
          ),
        ),
      );
      expect(find.text('192.168.0.117:21119'), findsOneWidget);
      expect(find.text('临时密码'), findsNothing);
      expect(find.text('桌面进程运行中'), findsOneWidget);
      await t.tap(find.text('服务密码与端口'));
      expect(edits, 1);
    },
  );

  Future<void> open(
    WidgetTester t,
    BrokerCommand command, {
    List<String> ips = const ['192.168.0.117'],
  }) async {
    await t.pumpWidget(
      MaterialApp(
        theme: pilotTheme,
        home: Scaffold(
          body: WindowsServiceDialog(ips: ips, command: command),
        ),
      ),
    );
    await t.pumpAndSettle();
  }

  testWidgets('read-only install, stop confirmation and removal cancellation', (
    t,
  ) async {
    final calls = <BrokerAction>[];
    await open(t, (action, ip, port, control, system) async {
      calls.add(action);
      if (action == BrokerAction.install) {
        expect(ip, '192.168.0.117');
        expect(port, 21118);
        expect(control, false);
        expect(system, false);
        return (
          desktop: 'running',
          system: false,
          state: BrokerState.running,
          endpoint: '192.168.0.117:21119',
          pin: 'a' * 64,
        );
      }
      return (
        desktop: null,
        system: false,
        state: action == BrokerAction.stop
            ? BrokerState.stopped
            : BrokerState.absent,
        pin: null,
        endpoint: null,
      );
    });
    expect(calls, [BrokerAction.status]);
    await t.tap(find.text('安装常驻服务'));
    await t.pumpAndSettle();
    expect(find.text('192.168.0.117:21119'), findsOneWidget);
    expect(find.byType(SelectableText), findsOneWidget);
    await t.tap(find.text('停用服务'));
    await t.pumpAndSettle();
    await t.tap(find.text('确认'));
    await t.pumpAndSettle();
    expect(find.text('启动服务'), findsOneWidget);
    await t.tap(find.text('卸载服务'));
    await t.pumpAndSettle();
    await t.tap(find.text('取消'));
    await t.pumpAndSettle();
    expect(calls, [
      BrokerAction.status,
      BrokerAction.install,
      BrokerAction.stop,
    ]);
  });

  testWidgets(
    'invalid port stays local, control requires opt-in, UAC cancellation is visible',
    (t) async {
      var attempts = 0;
      await open(t, (action, ip, port, control, system) async {
        if (action == BrokerAction.install) {
          attempts++;
          expect(control, true);
          expect(port, 33445);
          throw StateError('24');
        }
        return (
          desktop: null,
          system: false,
          state: BrokerState.absent,
          pin: null,
          endpoint: null,
        );
      });
      await t.enterText(find.byType(TextField), '9');
      await t.tap(find.text('安装常驻服务'));
      await t.pumpAndSettle();
      expect(attempts, 0);
      await t.enterText(find.byType(TextField), '33445');
      await t.ensureVisible(find.byType(Switch).first);
      await t.tap(find.byType(Switch).first);
      await t.pumpAndSettle();
      await t.tap(find.text('安装常驻服务'));
      await t.pumpAndSettle();
      expect(attempts, 1);
      expect(find.text('已取消管理员授权。'), findsOneWidget);
    },
  );

  testWidgets(
    'missing worker requires explicit resume, not a service restart',
    (t) async {
      final calls = <BrokerAction>[];
      await open(t, (action, ip, port, control, system) async {
        calls.add(action);
        return (
          state: BrokerState.running,
          desktop: action == BrokerAction.resume ? 'running' : 'missing',
          system: false,
          endpoint: '192.168.0.117:31286',
          pin: null,
        );
      });
      for (final answer in ['取消', '确认']) {
        await t.tap(find.text('恢复桌面共享'));
        await t.pumpAndSettle();
        expect(calls, [BrokerAction.status]);
        await t.tap(find.text(answer));
        await t.pumpAndSettle();
      }
      expect(calls, [BrokerAction.status, BrokerAction.resume]);
      expect(find.text('恢复桌面共享'), findsNothing);
    },
  );

  testWidgets('system mode is off by default and needs its own confirmation', (
    t,
  ) async {
    final installs = <bool>[];
    await open(t, (action, ip, port, control, system) async {
      if (action == BrokerAction.install) installs.add(system);
      return (
        desktop: action == BrokerAction.install ? 'running' : null,
        system: system,
        state: action == BrokerAction.install
            ? BrokerState.running
            : BrokerState.absent,
        endpoint: null,
        pin: null,
      );
    });
    expect(t.widget<Switch>(find.byType(Switch).last).value, false);
    await t.ensureVisible(find.byType(Switch).last);
    await t.tap(find.byType(Switch).last);
    await t.pumpAndSettle();
    for (final answer in ['取消', '启用并安装']) {
      await t.tap(find.text('安装常驻服务'));
      await t.pumpAndSettle();
      expect(find.text('启用系统模式？'), findsOneWidget);
      expect(installs, isEmpty);
      await t.tap(find.text(answer));
      await t.pumpAndSettle();
    }
    expect(installs, [true]);
    expect(find.textContaining('系统模式已启用'), findsOneWidget);
  });

  testWidgets('status failure never offers a blind install', (t) async {
    await open(t, (a, b, c, d, e) async => throw StateError('1'));
    expect(find.text('安装常驻服务'), findsNothing);
    expect(find.text('状态未知'), findsOneWidget);
  });
}
