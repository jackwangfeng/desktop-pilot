import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:pilot_viewer/connection_home.dart';

void main() {
  testWidgets(
    'Connection home keeps credentials obscured and handles narrow screens',
    (tester) async {
      final address = TextEditingController();
      final focus = FocusNode();
      addTearDown(address.dispose);
      addTearDown(focus.dispose);
      addTearDown(() => tester.binding.setSurfaceSize(null));
      int edits = 0;
      String? connected;
      String? removed;
      final page = ConnectionHome(
        machine: 'Workstation',
        serviceManaged: true,
        editPassword: () => edits++,
        active: true,
        deviceId: '123456789',
        address: address,
        fieldFocus: focus,
        expectedHost: null,
        onDeselect: () {},
        onConnect: () => connected = address.text,
        hosts: const ['192.168.0.117:21128', '912345678'],
        canResume: (h) => h.startsWith('192.'),
        onSelect: (h) => connected = h,
        onRemove: (h) => removed = h,
        sharing: OutlinedButton(onPressed: () {}, child: const Text('共享本机')),
        transfer: OutlinedButton(onPressed: () {}, child: const Text('传输文件')),
      );
      await tester.binding.setSurfaceSize(const Size(1100, 700));
      await tester.pumpWidget(
        MaterialApp(
          theme: ThemeData.dark(),
          home: Scaffold(body: page),
        ),
      );
      expect(find.text('123 456 789'), findsOneWidget);
      expect(find.byTooltip('复制本机 ID'), findsOneWidget);
      await tester.tap(find.text('普通共享永久密码'));
      expect(edits, 1);
      await tester.tap(find.text('关于 DesktopPilot'));
      await tester.pumpAndSettle();
      expect(find.text('深圳市玖陆零壹科技有限责任公司'), findsOneWidget);
      await tester.tap(find.byTooltip('关闭'));
      await tester.pumpAndSettle();
      expect(find.text('912 345 678'), findsOneWidget);
      await tester.tap(find.text('192.168.0.117:21128'));
      expect(connected, '192.168.0.117:21128');
      await tester.tap(find.text('912 345 678'));
      expect(connected, '912345678');
      await tester.tap(find.byTooltip('移除设备').first);
      expect(removed, '192.168.0.117:21128');
      await tester.tap(find.byTooltip('列表视图'));
      await tester.pumpAndSettle();
      await tester.enterText(find.byType(TextField), '123456789');
      await tester.pump();
      expect(
        tester.widget<TextField>(find.byType(TextField)).obscureText,
        isFalse,
      );
      await tester.tap(find.text('连接'));
      expect(connected, '123456789');
      await tester.enterText(
        find.byType(TextField),
        'pilot+tls://10.0.0.1:45678#secret',
      );
      await tester.pump();
      expect(
        tester.widget<TextField>(find.byType(TextField)).obscureText,
        isTrue,
      );
      await tester.tap(find.byTooltip('显示链接'));
      await tester.pumpAndSettle();
      expect(
        tester.widget<TextField>(find.byType(TextField)).obscureText,
        isFalse,
      );
      await tester.tap(find.byTooltip('清空'));
      await tester.pumpAndSettle();
      expect(address.text, isEmpty);
      for (final size in [
        const Size(740, 450),
        const Size(320, 480),
        const Size(340, 680),
      ]) {
        await tester.binding.setSurfaceSize(size);
        await tester.pumpAndSettle();
        expect(tester.takeException(), isNull);
      }
    },
  );
}
