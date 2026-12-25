import 'dart:async';
import 'dart:convert';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart' show FocusNode, KeyEventResult;

typedef PilotEvent = Map<String, Object>;

/// Holds only unsent input. A drained batch is never put back on a retry.
class RemoteInput {
  RemoteInput({this.wake, this.readPaste});
  final Future<String?> Function()? readPaste;
  bool pasteText = false;
  bool _remoteCopy = false;

  Future<void> _resolvePaste(PilotEvent ticket) async {
    String? text;
    try {
      text = await readPaste!();
    } finally {
      // A disarm clears the queue. A late clipboard result cannot cross sessions.
      if (_queue.contains(ticket)) {
        if (full && pasteText && text != null) {
          ticket['kind'] = 'pasteText';
          ticket['text'] = text;
        } else {
          _queue.remove(ticket);
        }
        wake?.call();
      }
    }
  }

  final void Function()? wake;
  bool instant = false;
  bool ime = false;
  bool winIme = false;
  bool useRemoteKeys = true;
  PhysicalKeyboardKey? _shiftTap;
  bool get composing => full && ime && useRemoteKeys;

  void toggleIme() {
    if (!composing || !winIme || _pointer != null || _queue.length >= 32) {
      return;
    }
    _flushClick();
    _enqueue({'kind': 'toggleIme'});
  }

  void switchIme() {
    if (!composing || _pointer != null || _queue.length >= 32) return;
    _flushClick();
    _enqueue({'kind': 'switchIme'});
  }

  bool get dragging => _beat != null;
  bool get fast => full && instant;
  // Clipboard writes use the authenticated frame stream, including the first paste.
  bool get pastePending => _queue.firstOrNull?['kind'] == 'pasteText';
  bool get pending => _queue.isNotEmpty
      ? _queue.first['kind'] != 'readingPaste'
      : _hover != null && origin == null;
  Offset? _first, _last, _sentDown;
  int? _pointer;
  Timer? _beat;

  void _enqueue(PilotEvent event) {
    _queue.add(event);
    wake?.call();
  }

  PilotEvent _at(String kind, Offset p) => {
    'kind': kind,
    'x': p.dx.floor(),
    'y': p.dy.floor(),
  };

  void press(int pointer, Offset point) {
    // Reserve room for a complete drag even under backpressure.
    if (!fast || _pointer != null || _queue.length > 29) return;
    _hover = null;
    _shiftTap = null;
    _pointer = pointer;
    origin = _last = point;
  }

  void motion(int pointer, Offset point) {
    if (pointer != _pointer) return;
    if (_beat == null) {
      if ((point - origin!).distance < 3) return;
      _flushClick();
      _enqueue(_at('down', origin!));
      _beat = Timer.periodic(
        const Duration(milliseconds: 380),
        (_) => _dragMove(),
      );
    }
    _last = point;
    _dragMove();
  }

  void _dragMove() {
    if (_queue.lastOrNull?['kind'] == 'dragMove') _queue.removeLast();
    _enqueue(_at('dragMove', _last!));
  }

  void cancelPointer() {
    final pointer = _pointer;
    if (pointer != null) release(pointer, null);
  }

  void release(int pointer, Offset? point) {
    if (_pointer != pointer) return;
    _pointer = null;
    origin = null;
    if (_beat != null) {
      _beat!.cancel();
      _beat = null;
      _enqueue(_at('up', point ?? _last!));
    } else if (point != null) {
      click(point);
    }
    _last = null;
  }

  final _queue = <PilotEvent>[];
  Timer? _wait;
  PilotEvent? _click;
  bool enabled = false, desktop = false;
  bool get full => enabled && desktop;
  Offset? _hover;
  Offset? origin;
  void move(Offset point) {
    if (full && _click == null && _pointer == null) {
      _hover = point;
      wake?.call();
    }
  }

  void drag(Offset? end) {
    final start = origin;
    origin = null;
    if (!full || start == null || end == null || start == end) return;
    _flushClick();
    if (_queue.length >= 32) return;
    _enqueue({
      'kind': 'drag',
      'x': start.dx.floor(),
      'y': start.dy.floor(),
      'toX': end.dx.floor(),
      'toY': end.dy.floor(),
    });
  }

  static const _shortcuts = {
    'a',
    'c',
    'v',
    'x',
    'z',
    's',
    'f',
    'w',
    't',
    'l',
    'space',
    'tab',
  };
  void shortcut(String key) {
    if (!full || _pointer != null || !_shortcuts.contains(key)) return;
    _flushClick();
    if (_queue.length >= 32) return;
    if (key == 'c' || key == 'x') _remoteCopy = true;
    if (key == 'v' && pasteText && !_remoteCopy && readPaste != null) {
      final ticket = <String, Object>{'kind': 'readingPaste'};
      _queue.add(ticket);
      unawaited(_resolvePaste(ticket));
      return;
    }
    _enqueue({'kind': 'shortcut', 'key': key});
  }

  void disarm({bool release = false}) {
    _beat?.cancel();
    _beat = null;
    _pointer = null;
    _first = _last = null;
    enabled = false;
    _shiftTap = null;
    _hover = null;
    origin = null;
    _queue.clear();
    _remoteCopy = false;
    if (release && _sentDown != null) {
      _enqueue(_at('up', _sentDown!));
    } else {
      _sentDown = null;
    }
    _wait?.cancel();
    _click = null;
  }

  List<PilotEvent> drain() {
    final h = _hover;
    if (full &&
        h != null &&
        origin == null &&
        _click == null &&
        _queue.length < 8) {
      _queue.add(_at('move', h));
      _hover = null;
    }
    final batch = <PilotEvent>[];
    for (final event in _queue.take(8)) {
      if (event['kind'] == 'readingPaste') break;
      if (event['kind'] == 'pasteText') {
        if (batch.isEmpty) batch.add(event);
        break;
      }
      batch.add(event);
    }
    _queue.removeRange(0, batch.length);
    for (final event in batch) {
      switch (event['kind']) {
        case 'down':
        case 'dragMove':
          _sentDown = Offset(
            (event['x'] as int).toDouble(),
            (event['y'] as int).toDouble(),
          );
        case 'up':
          _sentDown = null;
      }
    }
    return batch;
  }

  void _flushClick() {
    _hover = null;
    _wait?.cancel();
    _first = null;
    if (_click != null) _enqueue(_click!);
    _click = null;
  }

  void click(Offset point, {bool right = false}) {
    if (!enabled || _pointer != null || _queue.length >= 32) return;
    if (fast && !right) {
      final previous = _first;
      _flushClick();
      if (previous != null && (previous - point).distance <= 5) {
        _enqueue(_at('second', point));
      } else {
        _enqueue({..._at('click', point), 'button': 'left', 'count': 1});
        _first = point;
        _wait = Timer(const Duration(milliseconds: 280), () => _first = null);
      }
      return;
    }
    final first = _click;
    final x = point.dx.floor(), y = point.dy.floor();
    if (!right &&
        first != null &&
        (x - (first['x'] as int)).abs() <= 5 &&
        (y - (first['y'] as int)).abs() <= 5) {
      first['count'] = 2;
      _flushClick();
      return;
    }
    _flushClick();
    _click = {
      'kind': 'click',
      'x': x,
      'y': y,
      'button': right ? 'right' : 'left',
      'count': 1,
    };
    if (right) {
      _flushClick();
    } else {
      _wait = Timer(const Duration(milliseconds: 280), _flushClick);
    }
  }

  void scroll(Offset point, double delta) {
    if (!enabled || _pointer != null || delta.round() == 0) return;
    _flushClick();
    if (_queue.length >= 32) return;
    _enqueue({
      'kind': 'scroll',
      'x': point.dx.floor(),
      'y': point.dy.floor(),
      'dy': delta.round().clamp(-600, 600),
    });
  }

  static final _keys = {
    LogicalKeyboardKey.enter: 'enter',
    LogicalKeyboardKey.numpadEnter: 'enter',
    LogicalKeyboardKey.backspace: 'backspace',
    LogicalKeyboardKey.delete: 'delete',
    LogicalKeyboardKey.tab: 'tab',
    LogicalKeyboardKey.arrowLeft: 'left',
    LogicalKeyboardKey.arrowRight: 'right',
    LogicalKeyboardKey.arrowUp: 'up',
    LogicalKeyboardKey.arrowDown: 'down',
    LogicalKeyboardKey.escape: 'escape',
  };
  static final _nonPrintable = RegExp(r'[\x00-\x1f\x7f-\x9f\u2028\u2029]');
  KeyEventResult key(FocusNode node, KeyEvent event) {
    final keyboard = HardwareKeyboard.instance;
    // Microsoft Pinyin uses a lone Shift release for Chinese/English.
    // Never toggle for Shift+letter, Ctrl+Shift or a lost focus event.
    final priorShift = _shiftTap;
    _shiftTap = null;
    if (winIme &&
        composing &&
        !event.synthesized &&
        _pointer == null &&
        (event.physicalKey == PhysicalKeyboardKey.shiftLeft ||
            event.physicalKey == PhysicalKeyboardKey.shiftRight)) {
      if (event is KeyDownEvent && keyboard.physicalKeysPressed.length == 1) {
        _shiftTap = event.physicalKey;
      } else if (event is KeyUpEvent &&
          priorShift == event.physicalKey &&
          keyboard.physicalKeysPressed.isEmpty) {
        toggleIme();
      }
      return KeyEventResult.handled;
    }
    if (!enabled ||
        _pointer != null ||
        event is KeyUpEvent ||
        keyboard.isAltPressed) {
      return KeyEventResult.ignored;
    }
    if (composing &&
        !keyboard.isMetaPressed &&
        !keyboard.isShiftPressed &&
        ((event.logicalKey == LogicalKeyboardKey.f4 &&
                !keyboard.isControlPressed) ||
            (event.logicalKey == LogicalKeyboardKey.space &&
                keyboard.isControlPressed))) {
      if (event is KeyDownEvent) switchIme();
      return KeyEventResult.handled;
    }
    if (keyboard.isControlPressed || keyboard.isMetaPressed) {
      final shortcutKey =
          event.physicalKey == PhysicalKeyboardKey.keyV &&
              event.logicalKey.keyLabel.length != 1
          ? 'v'
          : event.physicalKey == PhysicalKeyboardKey.keyC &&
                event.logicalKey.keyLabel.length != 1
          ? 'c'
          : event.logicalKey == LogicalKeyboardKey.space
          ? 'space'
          : event.logicalKey.keyLabel.toLowerCase();
      if (!full ||
          keyboard.isShiftPressed ||
          !_shortcuts.contains(shortcutKey)) {
        return KeyEventResult.ignored;
      }
      if (event is KeyDownEvent) shortcut(shortcutKey);
      return KeyEventResult.handled;
    }
    // Use the USB keyboard usage even if Windows produced no character.
    final hid = event.physicalKey.usbHidUsage;
    final usage = hid & 0xffff;
    if (composing &&
        hid >> 16 == 7 &&
        ((usage >= 4 && usage <= 49) ||
            (usage >= 51 && usage <= 56) ||
            usage == 75 ||
            usage == 78 ||
            (usage >= 84 && usage <= 99))) {
      _flushClick();
      if (_queue.length < 32) {
        _enqueue({
          'kind': 'physical',
          'usage': usage,
          'shift': keyboard.isShiftPressed,
        });
      }
      return KeyEventResult.handled;
    }
    final key = _keys[event.logicalKey];
    final text = event.character;
    if (key == null &&
        (text == null ||
            text.isEmpty ||
            _nonPrintable.hasMatch(text) ||
            utf8.encode(text).length > 32)) {
      return KeyEventResult.ignored;
    }
    _flushClick();
    if (_queue.length >= 32) return KeyEventResult.handled;
    if (key != null) {
      _enqueue({'kind': 'key', 'key': key});
    } else {
      final tail = _queue.lastOrNull;
      if (tail != null &&
          tail['kind'] == 'text' &&
          utf8.encode('${tail['text']}$text').length <= 32) {
        tail['text'] = '${tail['text']}$text';
      } else {
        _enqueue({'kind': 'text', 'text': text!});
      }
    }
    return KeyEventResult.handled;
  }
}
