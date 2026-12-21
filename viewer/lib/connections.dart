import 'dart:convert';
import 'dart:io';
import 'password_login.dart';

/// The invitation is a capability. Keep it in memory for reconnects, and
/// persist only the host IP after an authenticated frame has been received.
class Connections {
  Connections(this.file);
  final File? file;
  final _hosts = <String>[];
  final _invites = <String, String>{};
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

  void load() {
    try {
      if (file == null || !file!.existsSync() || file!.lengthSync() > 4096) {
        return;
      }
      final entries = jsonDecode(file!.readAsStringSync());
      if (entries is List) {
        _hosts.addAll(
          entries
              .whereType<String>()
              .where((h) => _ipv4(h) || isDeviceId(h))
              .toSet()
              .take(6),
        );
      }
    } catch (_) {
      /* Unavailable history never prevents a connection. */
    }
  }

  void remember(String address) {
    final relay = relayMatch(address);
    if (relay == null && !address.startsWith('pilot+tls://')) return;
    final ip = relay?[1] ?? Uri.parse(address).host;
    if (relay == null && !_ipv4(ip)) return;
    _hosts.remove(ip);
    _hosts.insert(0, ip);
    _invites[ip] = address;
    while (_hosts.length > 6) {
      _invites.remove(_hosts.removeLast());
    }
    _save();
  }

  void expire(String host) => _invites.remove(host);

  void forget(String host) {
    _hosts.remove(host);
    _invites.remove(host);
    _save();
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
