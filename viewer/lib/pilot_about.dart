import 'package:flutter/foundation.dart';
import 'package:flutter/material.dart';
import 'pilot_theme.dart';
import 'package:flutter/services.dart';

import 'pilot_logo.dart';
import 'pilot_update.dart'
    if (dart.library.js_interop) 'pilot_update_stub.dart';

const pilotCompany = '深圳市玖陆零壹科技有限责任公司';
const pilotVersion = '0.21.0';
const pilotBuild = '106';
const _ink = PilotColors.ink;
const _muted = PilotColors.muted;

String get _platform => kIsWeb
    ? 'Web'
    : switch (defaultTargetPlatform) {
        TargetPlatform.macOS => 'macOS',
        TargetPlatform.iOS => 'iOS',
        _ =>
          defaultTargetPlatform.name[0].toUpperCase() +
              defaultTargetPlatform.name.substring(1),
      };

void registerViewerFontLicense() {
  LicenseRegistry.addLicense(() async* {
    yield LicenseEntryWithLineBreaks([
      'Noto Sans CJK',
    ], await rootBundle.loadString('assets/ViewerText-LICENSE'));
  });
}

Future<void> showPilotAbout(BuildContext context) =>
    showDialog<void>(context: context, builder: (_) => const _About());

class _About extends StatefulWidget {
  const _About();
  @override
  State<_About> createState() => _AboutState();
}

class _AboutState extends State<_About> {
  String _copyLabel = '复制版本信息';

  Future<void> _copy() async {
    // Only public product metadata belongs on the clipboard.
    try {
      await Clipboard.setData(
        ClipboardData(
          text:
              'DesktopPilot $pilotVersion ($pilotBuild) · $_platform\n$pilotCompany',
        ),
      );
      if (mounted) setState(() => _copyLabel = '已复制');
    } catch (_) {
      if (mounted) setState(() => _copyLabel = '复制失败，请重试');
    }
  }

  @override
  Widget build(BuildContext context) {
    final narrow = MediaQuery.sizeOf(context).width < 420;
    final pad = narrow ? 16.0 : 26.0;
    return Dialog(
      insetPadding: const EdgeInsets.all(14),
      constraints: const BoxConstraints(maxWidth: 448),
      shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(18)),
      clipBehavior: Clip.antiAlias,
      backgroundColor: Colors.white,
      child: SingleChildScrollView(
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Container(
              padding: EdgeInsets.fromLTRB(pad, 10, 10, 22),
              decoration: const BoxDecoration(
                gradient: LinearGradient(
                  colors: [Color(0xffeaf2ff), Color(0xfff5faff)],
                ),
              ),
              child: Column(
                children: [
                  Row(
                    children: [
                      const Expanded(
                        child: Text(
                          '关于 DesktopPilot',
                          style: TextStyle(color: _muted, fontSize: 13),
                        ),
                      ),
                      IconButton(
                        tooltip: '关闭',
                        onPressed: () => Navigator.pop(context),
                        icon: const Icon(
                          Icons.close_rounded,
                          color: _muted,
                          size: 20,
                        ),
                      ),
                    ],
                  ),
                  const SizedBox(height: 6),
                  Row(
                    children: [
                      const PilotLogo(54),
                      const SizedBox(width: 14),
                      const Expanded(
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: [
                            FittedBox(
                              fit: BoxFit.scaleDown,
                              child: Text(
                                'DesktopPilot',
                                style: TextStyle(
                                  fontSize: 26,
                                  fontWeight: FontWeight.w700,
                                  letterSpacing: -.7,
                                  color: _ink,
                                ),
                              ),
                            ),
                            Text(
                              '远程桌面与 AI 自动化',
                              style: TextStyle(color: _muted, fontSize: 13),
                            ),
                          ],
                        ),
                      ),
                    ],
                  ),
                ],
              ),
            ),
            Padding(
              padding: EdgeInsets.fromLTRB(pad, 20, pad, 14),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  Row(
                    children: [
                      for (final (label, value) in [
                        ('版本', pilotVersion),
                        ('构建号', pilotBuild),
                        ('平台', _platform),
                      ])
                        Expanded(
                          child: Column(
                            crossAxisAlignment: CrossAxisAlignment.start,
                            children: [
                              Text(
                                label,
                                style: const TextStyle(
                                  color: _muted,
                                  fontSize: 12,
                                ),
                              ),
                              const SizedBox(height: 4),
                              FittedBox(
                                fit: BoxFit.scaleDown,
                                child: Text(
                                  value,
                                  style: const TextStyle(
                                    color: _ink,
                                    fontSize: 17,
                                    fontWeight: FontWeight.w600,
                                  ),
                                ),
                              ),
                            ],
                          ),
                        ),
                    ],
                  ),
                  const Divider(height: 36, color: Color(0xffe0e7f1)),
                  const Text(
                    '开发公司',
                    style: TextStyle(color: _muted, fontSize: 12),
                  ),
                  const SizedBox(height: 5),
                  const Text(
                    pilotCompany,
                    style: TextStyle(
                      color: _ink,
                      fontSize: 15,
                      fontWeight: FontWeight.w600,
                    ),
                  ),
                  const SizedBox(height: 5),
                  const Text(
                    '© 2026 版权所有',
                    style: TextStyle(color: _muted, fontSize: 12),
                  ),
                  const SizedBox(height: 20),
                  Wrap(
                    alignment: WrapAlignment.spaceBetween,
                    crossAxisAlignment: WrapCrossAlignment.center,
                    children: [
                      TextButton(
                        onPressed: () => showLicensePage(
                          context: context,
                          applicationName: 'DesktopPilot',
                          applicationVersion: '$pilotVersion ($pilotBuild)',
                          applicationLegalese: '© 2026 $pilotCompany',
                        ),
                        child: const Text('开源许可'),
                      ),
                      if (supportsPilotUpdate)
                        TextButton(
                          onPressed: () => checkPilotUpdate(context),
                          child: const Text('检查更新'),
                        ),
                      FilledButton.icon(
                        style: FilledButton.styleFrom(
                          padding: const EdgeInsets.symmetric(horizontal: 15),
                          shape: RoundedRectangleBorder(
                            borderRadius: BorderRadius.circular(9),
                          ),
                        ),
                        onPressed: _copy,
                        icon: Icon(
                          _copyLabel == '已复制'
                              ? Icons.check_rounded
                              : Icons.copy_rounded,
                          size: 16,
                        ),
                        label: Text(_copyLabel),
                      ),
                    ],
                  ),
                ],
              ),
            ),
          ],
        ),
      ),
    );
  }
}
