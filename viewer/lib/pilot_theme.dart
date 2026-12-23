import 'package:flutter/material.dart';

abstract final class PilotColors {
  static const blue = Color(0xff205fe3);
  static const ink = Color(0xff192941);
  static const muted = Color(0xff586b86);
  static const line = Color(0xffdce4ef);
  static const soft = Color(0xfff2f6fd);
  static const tint = Color(0xffe6efff);
  static const green = Color(0xff098469);
  static const danger = Color(0xffb42e38);
}

const pilotShape = RoundedRectangleBorder(
  borderRadius: BorderRadius.all(Radius.circular(9)),
);
const _fieldBorder = OutlineInputBorder(
  borderRadius: BorderRadius.all(Radius.circular(9)),
  borderSide: BorderSide(color: Color(0xffbfcee2)),
);
const pilotNote = TextStyle(
  fontFamily: 'Roboto',
  fontSize: 13,
  height: 1.5,
  color: PilotColors.muted,
);

// Dialog routes live above the home page. Keep the theme above the Navigator.
final pilotTheme = ThemeData(
  useMaterial3: true,
  fontFamily: 'Roboto',
  scaffoldBackgroundColor: Colors.white,
  colorScheme: const ColorScheme.light(
    primary: PilotColors.blue,
    onPrimary: Colors.white,
    primaryContainer: PilotColors.tint,
    onPrimaryContainer: PilotColors.blue,
    secondary: PilotColors.blue,
    secondaryContainer: PilotColors.tint,
    onSecondaryContainer: PilotColors.blue,
    surface: Colors.white,
    surfaceTint: Colors.transparent,
    surfaceContainer: PilotColors.soft,
    surfaceContainerLow: PilotColors.soft,
    surfaceContainerHigh: PilotColors.soft,
    surfaceContainerHighest: PilotColors.line,
    onSurface: PilotColors.ink,
    onSurfaceVariant: PilotColors.muted,
    outline: Color(0xffbfcee2),
    outlineVariant: PilotColors.line,
    error: PilotColors.danger,
  ),
  dividerColor: PilotColors.line,
  iconTheme: const IconThemeData(color: PilotColors.muted, size: 20),
  dialogTheme: const DialogThemeData(
    backgroundColor: Colors.white,
    shape: RoundedRectangleBorder(
      borderRadius: BorderRadius.all(Radius.circular(16)),
    ),
    insetPadding: EdgeInsets.all(16),
    titleTextStyle: TextStyle(
      fontFamily: 'Roboto',
      fontSize: 19,
      fontWeight: FontWeight.w600,
      color: PilotColors.ink,
    ),
    contentTextStyle: TextStyle(
      fontFamily: 'Roboto',
      fontSize: 14,
      height: 1.5,
      color: PilotColors.ink,
    ),
    actionsPadding: EdgeInsets.fromLTRB(24, 0, 24, 20),
  ),
  listTileTheme: const ListTileThemeData(
    contentPadding: EdgeInsets.zero,
    titleTextStyle: TextStyle(
      fontFamily: 'Roboto',
      fontSize: 14,
      fontWeight: FontWeight.w600,
      color: PilotColors.ink,
    ),
    subtitleTextStyle: pilotNote,
    minVerticalPadding: 8,
  ),
  inputDecorationTheme: InputDecorationThemeData(
    border: _fieldBorder,
    enabledBorder: _fieldBorder,
    disabledBorder: _fieldBorder.copyWith(
      borderSide: const BorderSide(color: PilotColors.line),
    ),
    focusedBorder: _fieldBorder.copyWith(
      borderSide: const BorderSide(color: PilotColors.blue, width: 1.6),
    ),
    contentPadding: const EdgeInsets.symmetric(horizontal: 14, vertical: 14),
    labelStyle: const TextStyle(
      fontFamily: 'Roboto',
      fontSize: 14,
      color: PilotColors.muted,
    ),
    prefixIconColor: PilotColors.muted,
  ),
  segmentedButtonTheme: SegmentedButtonThemeData(
    style: SegmentedButton.styleFrom(
      shape: pilotShape,
      side: const BorderSide(color: PilotColors.line),
      selectedBackgroundColor: PilotColors.tint,
      selectedForegroundColor: PilotColors.blue,
      foregroundColor: PilotColors.muted,
      minimumSize: const Size(0, 40),
      padding: const EdgeInsets.symmetric(horizontal: 8),
    ),
  ),
  filledButtonTheme: FilledButtonThemeData(
    style: FilledButton.styleFrom(
      shape: pilotShape,
      minimumSize: const Size(88, 42),
      textStyle: const TextStyle(
        fontFamily: 'Roboto',
        fontWeight: FontWeight.w600,
        fontSize: 15,
      ),
    ),
  ),
  outlinedButtonTheme: OutlinedButtonThemeData(
    style: OutlinedButton.styleFrom(
      shape: pilotShape,
      minimumSize: const Size(88, 42),
      side: const BorderSide(color: Color(0xffc0cff0)),
      backgroundColor: Colors.white,
    ),
  ),
  textButtonTheme: TextButtonThemeData(
    style: TextButton.styleFrom(shape: pilotShape),
  ),
);

class PilotTitle extends StatelessWidget {
  const PilotTitle(this.icon, this.label, {super.key});
  final IconData icon;
  final String label;
  @override
  Widget build(BuildContext context) => Row(
    children: [
      Container(
        width: 36,
        height: 36,
        decoration: const ShapeDecoration(
          color: PilotColors.tint,
          shape: pilotShape,
        ),
        child: Icon(icon, size: 21, color: PilotColors.blue),
      ),
      const SizedBox(width: 12),
      Expanded(child: Text(label)),
    ],
  );
}

class PilotSection extends StatelessWidget {
  const PilotSection(this.label, {super.key});
  final String label;
  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.only(bottom: 8),
    child: Text(
      label,
      style: const TextStyle(
        fontFamily: 'Roboto',
        fontSize: 14,
        fontWeight: FontWeight.w600,
        color: PilotColors.ink,
      ),
    ),
  );
}
