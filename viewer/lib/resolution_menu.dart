import 'package:flutter/material.dart';
import 'pilot_theme.dart';
import 'display_modes.dart';

class ResolutionMenu extends StatelessWidget {
  const ResolutionMenu({
    super.key,
    required this.info,
    required this.received,
    required this.control,
    required this.quality,
    required this.onQuality,
    required this.onMode,
  });

  final DisplayModes info;
  final Resolution received;
  final bool control;
  final int quality;
  final ValueChanged<int> onQuality;
  final ValueChanged<Resolution?> onMode;

  static const _accent = PilotColors.blue;
  static const _subtle = PilotColors.muted;

  @override
  Widget build(BuildContext context) {
    final screen = View.of(context).display.size;
    final outputLabel = switch (info.output) {
      DisplayOutput.system => '远端系统分辨率',
      DisplayOutput.headless => '无头显示器',
      DisplayOutput.virtualMonitor => '虚拟显示器',
      DisplayOutput.virtualAdapter => '虚拟显卡',
    };
    final match = info.closest(
      screen.isEmpty ? MediaQuery.sizeOf(context) : screen,
    );
    PopupMenuEntry<Object> section(String title) => PopupMenuItem<Object>(
      enabled: false,
      height: 36,
      child: Text(title, style: const TextStyle(fontSize: 12, color: _subtle)),
    );
    PopupMenuEntry<Object> item(
      Object value,
      String label, {
      bool selected = false,
      bool enabled = true,
      String? note,
    }) => PopupMenuItem<Object>(
      value: value,
      enabled: enabled && !selected,
      height: 38,
      child: Row(
        children: [
          Icon(selected ? Icons.check_rounded : null, size: 18, color: _accent),
          const SizedBox(width: 8),
          Expanded(
            child: Text(
              label,
              style: TextStyle(
                fontSize: 14,
                color: selected
                    ? _accent
                    : enabled
                    ? PilotColors.ink
                    : _subtle,
              ),
            ),
          ),
          if (note != null)
            Text(note, style: const TextStyle(fontSize: 12, color: _subtle)),
        ],
      ),
    );
    return PopupMenuButton<Object>(
      tooltip: '分辨率',
      position: PopupMenuPosition.under,
      color: Colors.white,
      constraints: const BoxConstraints(minWidth: 264, maxWidth: 310),
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(12),
        side: const BorderSide(color: PilotColors.line),
      ),
      icon: const Icon(Icons.monitor_outlined, color: _accent, size: 21),
      onSelected: (choice) {
        if (choice is int) {
          onQuality(choice);
        } else if (choice is Resolution) {
          onMode(choice);
        } else if (choice == 'restore') {
          onMode(null);
        }
      },
      itemBuilder: (_) => [
        section('传输分辨率上限  ·  当前 ${dimensions(received)}'),
        item(0, '自动', selected: quality == 0, note: '仅影响本机'),
        for (final (cap, label) in const [
          (720, '1280 × 720'),
          (1080, '1920 × 1080'),
          (1440, '2560 × 1440'),
          (2160, '3840 × 2160'),
        ])
          item(
            cap,
            label,
            selected: quality == cap,
            note: cap == 2160 ? '4K' : '${cap}p',
            enabled: switch (cap) {
              2160 => info.pixels.$1 > 2560 || info.pixels.$2 > 1440,
              1440 => info.pixels.$1 > 1920 || info.pixels.$2 > 1080,
              1080 => info.pixels.$1 > 1280 || info.pixels.$2 > 720,
              _ => true,
            },
          ),
        const PopupMenuDivider(),
        section('$outputLabel  ·  ${control ? '影响所有人' : '请先启用控制'}'),
        if (info.modes.length > 1)
          item(
            match,
            '匹配本机屏幕',
            note: dimensions(match),
            enabled: control && match != info.current,
          ),
        if (info.original != info.current)
          item(
            'restore',
            '恢复原分辨率',
            note: dimensions(info.original),
            enabled: control,
          ),
        for (final mode in info.modes)
          item(
            mode,
            dimensions(mode),
            enabled: control,
            selected: mode == info.current,
            note: info.modes.length == 1
                ? '系统仅提供此模式'
                : mode == info.original
                ? '原始'
                : null,
          ),
      ],
    );
  }
}
