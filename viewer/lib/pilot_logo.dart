import 'package:flutter/widgets.dart';

class PilotLogo extends StatelessWidget {
  const PilotLogo(this.size, {super.key});
  final double size;

  @override
  Widget build(BuildContext context) => Image.asset(
    'assets/DesktopPilot.png',
    width: size,
    height: size,
    excludeFromSemantics: true,
    filterQuality: FilterQuality.medium,
  );
}
