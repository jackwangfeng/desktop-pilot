import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'pilot_logo.dart';
import 'pilot_about.dart';

const _blue = Color(0xff205fe3);
const _ink = Color(0xff192941);
const _muted = Color(0xff586b86);
const _line = Color(0xffdce4ef);
const _soft = Color(0xfff2f6fd);
const _green = Color(0xff098469);
const _shape = RoundedRectangleBorder(
  borderRadius: BorderRadius.all(Radius.circular(9)),
);

/// Desktop connection manager. Remote credentials remain owned by the shell.
class ConnectionHome extends StatefulWidget {
  const ConnectionHome({
    super.key,
    required this.machine,
    required this.active,
    required this.deviceId,
    required this.address,
    required this.fieldFocus,
    required this.expectedHost,
    required this.onDeselect,
    required this.onConnect,
    required this.hosts,
    required this.canResume,
    required this.onSelect,
    required this.onRemove,
    this.sharing,
    this.transfer,
  });

  final String machine;
  final bool active;
  final String? deviceId, expectedHost;
  final TextEditingController address;
  final FocusNode fieldFocus;
  final VoidCallback onDeselect, onConnect;
  final List<String> hosts;
  final bool Function(String) canResume;
  final ValueChanged<String> onSelect, onRemove;
  final Widget? sharing, transfer;

  @override
  State<ConnectionHome> createState() => _ConnectionHomeState();
}

class _ConnectionHomeState extends State<ConnectionHome> {
  bool grid = true;
  bool reveal = false;
  bool get viewerOnly => widget.sharing == null;

  static final _theme = ThemeData(
    fontFamily: 'Roboto',
    colorScheme: const ColorScheme.light(
      primary: _blue,
      onSurface: _ink,
      surface: Colors.white,
      outline: _line,
    ),
    dividerColor: _line,
    iconTheme: const IconThemeData(color: _muted, size: 20),
    filledButtonTheme: FilledButtonThemeData(
      style: FilledButton.styleFrom(
        shape: _shape,
        minimumSize: const Size(120, 44),
        textStyle: const TextStyle(fontWeight: FontWeight.w600, fontSize: 15),
      ),
    ),
    outlinedButtonTheme: OutlinedButtonThemeData(
      style: OutlinedButton.styleFrom(
        shape: _shape,
        minimumSize: const Size(120, 44),
        side: const BorderSide(color: Color(0xffc0cff0)),
        backgroundColor: Colors.white,
      ),
    ),
  );

  @override
  void initState() {
    super.initState();
    widget.address.addListener(_mask);
  }

  @override
  void didUpdateWidget(ConnectionHome oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.address != widget.address) {
      oldWidget.address.removeListener(_mask);
      widget.address.addListener(_mask);
      reveal = false;
    }
  }

  @override
  void dispose() {
    widget.address.removeListener(_mask);
    super.dispose();
  }

  void _mask() {
    if (reveal && widget.address.text.isEmpty) setState(() => reveal = false);
  }

  Future<void> _paste() async {
    final before = widget.address.value;
    try {
      final text = (await Clipboard.getData(
        Clipboard.kTextPlain,
      ))?.text?.trim();
      if (!mounted || widget.address.value != before) return;
      if (text != null && text.isNotEmpty) {
        setState(() => reveal = false);
        widget.address.value = TextEditingValue(
          text: text,
          selection: TextSelection.collapsed(offset: text.length),
        );
        widget.fieldFocus.requestFocus();
        return;
      }
    } on PlatformException {
      // Never interpolate clipboard data into an error.
    }
    if (mounted) {
      ScaffoldMessenger.of(
        context,
      ).showSnackBar(const SnackBar(content: Text('无法读取剪贴板，请手动输入。')));
    }
  }

  Widget _input(bool small) => ValueListenableBuilder<TextEditingValue>(
    valueListenable: widget.address,
    builder: (_, value, child) {
      final secret = !RegExp(r'^[0-9.:\s-]*$').hasMatch(value.text);
      return TextField(
        controller: widget.address,
        focusNode: widget.fieldFocus,
        autocorrect: false,
        enableSuggestions: false,
        enableIMEPersonalizedLearning: false,
        obscureText: secret && !reveal,
        style: const TextStyle(fontSize: 17, color: _ink),
        onSubmitted: (_) => widget.onConnect(),
        decoration: InputDecoration(
          hintText: small ? '设备 ID、地址或邀请' : '设备 ID、IP 或邀请链接',
          hintStyle: const TextStyle(color: Color(0xff72829b), fontSize: 14),
          border: const OutlineInputBorder(
            borderRadius: BorderRadius.all(Radius.circular(10)),
          ),
          enabledBorder: const OutlineInputBorder(
            borderRadius: BorderRadius.all(Radius.circular(10)),
            borderSide: BorderSide(color: Color(0xffb9c9df)),
          ),
          prefixIcon: small
              ? null
              : const Icon(
                  Icons.desktop_windows_outlined,
                  size: 22,
                  color: _muted,
                ),
          contentPadding: const EdgeInsets.symmetric(
            vertical: 18,
            horizontal: 14,
          ),
          suffixIcon: Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              if (secret)
                IconButton(
                  tooltip: reveal ? '隐藏链接' : '显示链接',
                  onPressed: () => setState(() => reveal = !reveal),
                  icon: Icon(
                    reveal
                        ? Icons.visibility_off_outlined
                        : Icons.visibility_outlined,
                    size: 19,
                  ),
                ),
              if (value.text.isNotEmpty)
                IconButton(
                  tooltip: '清空',
                  onPressed: widget.address.clear,
                  icon: const Icon(Icons.close, size: 20),
                )
              else
                IconButton(
                  tooltip: '从剪贴板粘贴',
                  onPressed: _paste,
                  icon: const Icon(Icons.content_paste_rounded, size: 20),
                ),
            ],
          ),
        ),
      );
    },
  );

  Widget _local(bool wide) => Container(
    padding: EdgeInsets.fromLTRB(
      wide ? 28 : 20,
      wide ? 24 : 22,
      wide ? 28 : 20,
      24,
    ),
    child: Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Row(
          children: [
            const CircleAvatar(
              backgroundColor: Color(0xffdde9ff),
              foregroundColor: _blue,
              child: Icon(Icons.computer_rounded, size: 23),
            ),
            const SizedBox(width: 12),
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  const Text(
                    '本机设备',
                    style: TextStyle(color: _muted, fontSize: 12),
                  ),
                  Text(
                    widget.machine,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: const TextStyle(
                      fontWeight: FontWeight.w600,
                      fontSize: 16,
                    ),
                  ),
                ],
              ),
            ),
          ],
        ),
        if (!viewerOnly) ...[
          SizedBox(height: wide ? 20 : 16),
          const Text(
            '本机 ID',
            style: TextStyle(fontWeight: FontWeight.w600, fontSize: 15),
          ),
          if (widget.deviceId case final String id)
            Row(
              children: [
                Expanded(
                  child: FittedBox(
                    alignment: Alignment.centerLeft,
                    fit: BoxFit.scaleDown,
                    child: Text(
                      _display(id),
                      style: const TextStyle(
                        color: _blue,
                        fontSize: 28,
                        letterSpacing: 1,
                        fontWeight: FontWeight.w700,
                      ),
                    ),
                  ),
                ),
                IconButton(
                  tooltip: '复制本机 ID',
                  icon: const Icon(Icons.copy_outlined, size: 18),
                  onPressed: () async {
                    await Clipboard.setData(ClipboardData(text: id));
                    if (mounted) {
                      ScaffoldMessenger.of(context).showSnackBar(
                        const SnackBar(content: Text('本机 ID 已复制')),
                      );
                    }
                  },
                ),
              ],
            )
          else
            const Text(
              '— — —    — — —    — — —',
              style: TextStyle(
                color: Color(0xff94aace),
                fontSize: 16,
                height: 2.4,
              ),
            ),
          const SizedBox(height: 6),
          SizedBox(width: double.infinity, child: widget.sharing!),
        ] else ...[
          const SizedBox(height: 16),
          const Text(
            '此客户端仅支持连接远程设备。',
            style: TextStyle(color: _muted, fontSize: 13, height: 1.6),
          ),
        ],
      ],
    ),
  );

  static String _display(String host) => RegExp(r'^\d{9}$').hasMatch(host)
      ? '${host.substring(0, 3)} ${host.substring(3, 6)} ${host.substring(6)}'
      : host;

  Widget _peer(String host, double width) {
    final resume = widget.canResume(host);
    return SizedBox(
      width: width,
      child: Material(
        shape: const RoundedRectangleBorder(
          borderRadius: BorderRadius.all(Radius.circular(12)),
          side: BorderSide(color: _line),
        ),
        clipBehavior: Clip.antiAlias,
        child: InkWell(
          onTap: () => widget.onSelect(host),
          hoverColor: _soft,
          child: Padding(
            padding: const EdgeInsets.fromLTRB(14, 16, 6, 16),
            child: Row(
              children: [
                if (width >= 230) ...[
                  Container(
                    padding: const EdgeInsets.all(10),
                    decoration: BoxDecoration(
                      color: _soft,
                      borderRadius: BorderRadius.circular(10),
                    ),
                    child: const Icon(
                      Icons.desktop_windows_rounded,
                      color: _blue,
                      size: 23,
                    ),
                  ),
                  const SizedBox(width: 12),
                ],
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(
                        _display(host),
                        style: const TextStyle(
                          color: _ink,
                          fontWeight: FontWeight.w600,
                          fontSize: 15,
                        ),
                        overflow: TextOverflow.ellipsis,
                      ),
                      const SizedBox(height: 4),
                      Text(
                        resume ? '重新连接' : '需要重新验证',
                        style: TextStyle(
                          color: resume ? _green : _muted,
                          fontSize: 12,
                        ),
                      ),
                    ],
                  ),
                ),
                IconButton(
                  tooltip: '移除设备',
                  onPressed: () => widget.onRemove(host),
                  icon: const Icon(Icons.close_rounded, size: 18),
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }

  Widget _history(double width) {
    final empty = widget.hosts.isEmpty;
    final count = grid ? ((width + 12) / 252).floor().clamp(1, 3) : 1;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Row(
          children: [
            const Icon(Icons.history_rounded, size: 20, color: _blue),
            const SizedBox(width: 8),
            const Text(
              '最近连接',
              style: TextStyle(fontWeight: FontWeight.w600, fontSize: 16),
            ),
            const Spacer(),
            if (!empty && width >= 492)
              for (final option in [true, false])
                IconButton(
                  tooltip: option ? '卡片视图' : '列表视图',
                  isSelected: grid == option,
                  color: grid == option ? _blue : _muted,
                  onPressed: () => setState(() => grid = option),
                  icon: Icon(
                    option ? Icons.grid_view_rounded : Icons.view_list_outlined,
                    size: 20,
                  ),
                ),
          ],
        ),
        const SizedBox(height: 14),
        if (empty)
          Container(
            padding: const EdgeInsets.symmetric(vertical: 30, horizontal: 12),
            decoration: BoxDecoration(
              color: const Color(0xfff8fafd),
              borderRadius: BorderRadius.circular(12),
              border: Border.all(color: _line),
            ),
            width: double.infinity,
            child: const Column(
              children: [
                Icon(Icons.devices_rounded, color: Color(0xff91abd5), size: 48),
                SizedBox(height: 10),
                Text('暂无连接记录', style: TextStyle(color: _muted, fontSize: 14)),
                SizedBox(height: 5),
                Text(
                  '成功连接的设备会显示在这里',
                  textAlign: TextAlign.center,
                  style: TextStyle(color: _muted, fontSize: 12),
                ),
              ],
            ),
          )
        else
          Wrap(
            spacing: 12,
            runSpacing: 12,
            children: [
              for (final host in widget.hosts)
                _peer(host, (width - 12 * (count - 1)) / count),
            ],
          ),
      ],
    );
  }

  Widget _remote(bool wide) => Padding(
    padding: EdgeInsets.symmetric(
      horizontal: wide ? 40 : 20,
      vertical: wide ? 40 : 22,
    ),
    child: Center(
      child: ConstrainedBox(
        constraints: const BoxConstraints(maxWidth: 810),
        child: LayoutBuilder(
          builder: (_, constraints) => Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              const Text(
                '远程控制',
                style: TextStyle(fontWeight: FontWeight.w700, fontSize: 23),
              ),
              const SizedBox(height: 18),
              if (widget.expectedHost case final String host)
                InputChip(
                  label: Text(_display(host)),
                  onDeleted: widget.onDeselect,
                ),
              _input(constraints.maxWidth < 330),
              const SizedBox(height: 16),
              Align(
                alignment: Alignment.centerRight,
                child: Wrap(
                  spacing: 12,
                  runSpacing: 8,
                  alignment: WrapAlignment.end,
                  children: [
                    ?widget.transfer,
                    FilledButton.icon(
                      onPressed: widget.onConnect,
                      icon: const Icon(Icons.arrow_forward_rounded, size: 20),
                      iconAlignment: IconAlignment.end,
                      label: const Text('连接'),
                    ),
                  ],
                ),
              ),
              const SizedBox(height: 28),
              const Divider(height: 1, color: _line),
              const SizedBox(height: 22),
              _history(constraints.maxWidth),
            ],
          ),
        ),
      ),
    ),
  );

  @override
  Widget build(BuildContext context) => Theme(
    data: _theme,
    child: Material(
      color: Colors.white,
      child: SafeArea(
        child: Column(
          children: [
            Container(
              height: 62,
              padding: const EdgeInsets.symmetric(horizontal: 22),
              decoration: const BoxDecoration(
                border: Border(bottom: BorderSide(color: _line)),
              ),
              child: LayoutBuilder(
                builder: (_, bounds) => Row(
                  children: [
                    const PilotLogo(35),
                    const SizedBox(width: 10),
                    const Expanded(
                      child: FittedBox(
                        fit: BoxFit.scaleDown,
                        alignment: Alignment.centerLeft,
                        child: Text(
                          'DesktopPilot',
                          style: TextStyle(
                            fontSize: 20,
                            fontWeight: FontWeight.w700,
                            letterSpacing: -.4,
                          ),
                        ),
                      ),
                    ),
                    if (bounds.maxWidth >= 386)
                      TextButton.icon(
                        onPressed: () => showPilotAbout(context),
                        icon: const Icon(Icons.info_outline_rounded, size: 18),
                        label: const Text('关于 DesktopPilot'),
                      )
                    else
                      IconButton(
                        tooltip: '关于 DesktopPilot',
                        color: _blue,
                        onPressed: () => showPilotAbout(context),
                        icon: const Icon(Icons.info_outline_rounded),
                      ),
                  ],
                ),
              ),
            ),
            Expanded(
              child: LayoutBuilder(
                builder: (_, constraints) {
                  if (constraints.maxWidth < 740) {
                    return SingleChildScrollView(
                      child: Column(
                        children: [
                          _remote(false),
                          ColoredBox(color: _soft, child: _local(false)),
                        ],
                      ),
                    );
                  }
                  return Row(
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [
                      Container(
                        width: (constraints.maxWidth * .28).clamp(276, 338),
                        decoration: const BoxDecoration(
                          color: _soft,
                          border: Border(right: BorderSide(color: _line)),
                        ),
                        child: SingleChildScrollView(child: _local(true)),
                      ),
                      Expanded(
                        child: SingleChildScrollView(child: _remote(true)),
                      ),
                    ],
                  );
                },
              ),
            ),
            Container(
              height: 38,
              padding: const EdgeInsets.symmetric(horizontal: 20),
              decoration: const BoxDecoration(
                color: Color(0xfff8fafd),
                border: Border(top: BorderSide(color: _line)),
              ),
              child: Row(
                children: [
                  Icon(
                    Icons.circle,
                    size: 9,
                    color: widget.active ? _green : const Color(0xff8c9eb7),
                  ),
                  const SizedBox(width: 8),
                  Expanded(
                    child: Text(
                      viewerOnly
                          ? '仅查看'
                          : widget.active
                          ? '正在共享本机'
                          : '本机未共享',
                      style: TextStyle(
                        color: widget.active ? _green : _muted,
                        fontSize: 12,
                      ),
                    ),
                  ),
                  if (MediaQuery.sizeOf(context).width >= 480)
                    const Text(
                      '连接记录不保存密码或邀请链接',
                      style: TextStyle(color: _muted, fontSize: 12),
                    ),
                ],
              ),
            ),
          ],
        ),
      ),
    ),
  );
}
