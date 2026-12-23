import 'dart:convert';
import 'dart:io';

import 'password_login.dart';

/// Only explicit, canonical login endpoints can enter the address book.
/// Never replace a missing legacy port without user confirmation.
bool contactTarget(String value) =>
    (isDeviceId(value) || value.contains(':')) && loginTarget(value) == value;

class Contact {
  const Contact({this.alias = '', this.group = '', this.favorite = false});
  final String alias, group;
  final bool favorite;

  Contact toggleFavorite() =>
      Contact(alias: alias, group: group, favorite: !favorite);

  static bool validLabel(String text) =>
      text.runes.length <= 40 &&
      !RegExp(
        r'[\x00-\x1f\x7f\u202a-\u202e\u2066-\u2069]|://|#web=',
        caseSensitive: false,
      ).hasMatch(text);

  bool get valid => validLabel(alias) && validLabel(group);
}

/// An explicit address-book entry outlives the six-entry connection history.
/// No automatic migration from the input field, clipboard or invitation.
class ContactBook {
  ContactBook(this.file);
  final File? file;
  final _entries = <String, Contact>{};
  static const limit = 200;

  Contact? operator [](String key) => _entries[key];
  Iterable<String> get hosts => _entries.keys;
  List<String> get groups =>
      (_entries.values
          .map((entry) => entry.group)
          .where((label) => label.isNotEmpty)
          .toSet()
          .toList()
        ..sort());

  void load() {
    final source = file;
    if (source == null) return;
    try {
      if (!source.existsSync() || source.lengthSync() > 256 * 1024) return;
      final data = jsonDecode(source.readAsStringSync());
      if (data is! Map<String, dynamic>) return;
      for (final item in data.entries) {
        if (_entries.length >= limit) break;
        if (!contactTarget(item.key)) continue;
        if (item.value case {
          'alias': String alias,
          'group': String group,
          'favorite': bool favorite,
        }) {
          final contact = Contact(
            alias: alias,
            group: group,
            favorite: favorite,
          );
          if (contact.valid) _entries[item.key] = contact;
        }
      }
    } on FileSystemException {
      // An unavailable address book must not prevent ordinary login.
    } on FormatException {
      // A corrupt book must not affect invitation or credential handling.
    }
  }

  bool save(String target, Contact contact) {
    if (!contactTarget(target) ||
        !contact.valid ||
        (_entries.length >= limit && !_entries.containsKey(target))) {
      return false;
    }
    final old = _entries[target];
    _entries[target] = contact;
    if (_commit()) return true;
    if (old == null) {
      _entries.remove(target);
    } else {
      _entries[target] = old;
    }
    return false;
  }

  bool remove(String target) {
    final old = _entries.remove(target);
    if (old == null || _commit()) return true;
    _entries[target] = old;
    return false;
  }

  bool _commit() {
    final dest = file;
    if (dest == null) return false;
    final temp = File('${dest.path}.$pid.tmp');
    try {
      dest.parent.createSync(recursive: true);
      temp.createSync(exclusive: true);
      try {
        temp.writeAsStringSync(
          jsonEncode({
            for (final entry in _entries.entries)
              entry.key: {
                'alias': entry.value.alias,
                'group': entry.value.group,
                'favorite': entry.value.favorite,
              },
          }),
          flush: true,
        );
        temp.renameSync(dest.path);
      } finally {
        if (temp.existsSync()) temp.deleteSync();
      }
      return true;
    } on FileSystemException {
      return false;
    }
  }
}

/// Check only the selected peer. TLS/ALPN availability proves neither identity
/// nor a permission to control. No password, invitation, or relay join is sent.
Future<bool> contactAvailable(
  String target, {
  Future<String> Function(String) probe = probeFingerprint,
}) async {
  if (!contactTarget(target) || isDeviceId(target)) return false;
  try {
    await probe(target).timeout(const Duration(seconds: 5));
    return true;
  } catch (_) {
    return false;
  }
}
