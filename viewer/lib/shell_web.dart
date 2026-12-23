import 'package:flutter/widgets.dart';

Widget desktopShell(Widget viewer) => viewer;

VoidCallback? onFirstFrame;
bool Function(Object)? get recoverLogin => null;
String connectionError(Object error) {
  final reason = error.toString();
  if (reason.contains('missing_token') ||
      reason.contains('unauthorized') ||
      reason.contains('invalid_invitation')) {
    return '请重新打开完整的浏览器邀请链接。';
  }
  if (reason.contains('busy')) return '共享端的查看名额已满，正在重试…';
  return '连接中断，正在重试…';
}

VoidCallback? get replaceInvite => null;

final fullscreen = ValueNotifier(false);
bool get canFullscreen => false;
void toggleFullscreen() {}

void setRemoteKeyboard(bool active) {}

void setDragSurface(int texture, Rect bounds) {}

final bool dragPreviewEnabled = false;

final bool nativeMotionEnabled = false;
void setMotionSurface(int texture, Rect bounds, Offset? source) {}
