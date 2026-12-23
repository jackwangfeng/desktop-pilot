import 'dart:convert';
import 'dart:io';
import 'password_login.dart';
import 'contacts.dart';

/// The invitation is a capability. Keep it in memory for reconnects, and
/// persist only the IP:port or relay ID after an authenticated frame has been received.
class Connections {
  Connections(this.file);
  final File? file;
  late final contacts = ContactBook(
    file == null ? null : File('${file!.parent.path}/contacts.json'),
  );
  final _hosts = <String>[];
  final _invites = <String, String>{};
  final _sessions = <String, PasswordSession>{};
  PasswordSession? session(String host) => _sessions[host];
  List<String> get hosts => List.unmodifiable(_hosts);
  String? invite(String host) => _invites[host];

  static Connections local() {
    final env = Platform.environment;
    final dir = Platform.isWindows ? env['LOCALAPPDATA'] : env['HOME'];
    return Connections(
      dir == null ? null : File('$dir/.desktop-pilot/hosts.json'),
    );
  }

  static bool _ipv4(String ip) {
    final address = InternetAddress.tryParse(ip);
    return address?.type == InternetAddressType.IPv4 && address?.address == ip;
  }

  static bool _validEntry(String value) {
    if (isDeviceId(value) || _ipv4(value)) return true;
    final parts = value.split(':');
    if (parts.length != 2 || !_ipv4(parts.first)) return false;
    final port = int.tryParse(parts.last);
    return port != null && port > 0 && port <= 65535 && '$port' == parts.last;
  }

  // Only the address is a history key. Neither user info nor the fragment
  // containing the certificate pin and invitation may enter the file.
  static String? keyFor(String address) {
    final relay = relayMatch(address);
    if (relay != null) return relay[1];
    if (!address.startsWith('pilot+tls://')) return null;
    final uri = Uri.tryParse(address);
    if (uri == null || !uri.hasPort || uri.userInfo.isNotEmpty) return null;
    final key = '${uri.host}:${uri.port}';
    return _validEntry(key) ? key : null;
  }

  void load() {
    contacts.load();
    try {
      if (file == null || !file!.existsSync() || file!.lengthSync() > 4096) {
        return;
      }
      final entries = jsonDecode(file!.readAsStringSync());
      if (entries is List) {
        _hosts.addAll(
          entries.whereType<String>().where(_validEntry).toSet().take(6),
        );
      }
    } catch (_) {
      /* Unavailable history never prevents a connection. */
    }
  }

  String? remember(String address, {PasswordSession? session}) {
    final key = keyFor(address);
    if (key == null) return null;
    // An old IP-only entry was ambiguous. Replace it once the actual
    // destination is known, preserving other explicit ports on this IP.
    if (key.contains(':')) _hosts.remove(key.split(':').first);
    _hosts.remove(key);
    _hosts.insert(0, key);
    _invites[key] = address;
    if (session != null && session.link == address && session.matches(key)) {
      _sessions[key] = session;
    } else {
      _sessions.remove(key);
    }
    String? removed;
    if (_hosts.length > 6) {
      removed = _hosts.removeLast();
      _sessions.remove(removed);
      _invites.remove(removed);
    }
    _save();
    return removed;
  }

  void expire(String invitation) {
    final key = keyFor(invitation);
    if (_invites[key] != invitation) return;
    _sessions.remove(key);
    _invites.remove(key);
  }

  bool forget(String host) {
    _hosts.remove(host);
    _sessions.remove(host);
    _invites.remove(host);
    _save();
    return contacts.remove(host);
  }

  void _save() {
    if (file == null) return;
    try {
      file!.parent.createSync(recursive: true);
      file!.writeAsStringSync(jsonEncode(_hosts));
    } on FileSystemException {
      /* Read-only home directory. */
    }
  }
}
