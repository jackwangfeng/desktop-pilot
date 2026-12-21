import 'dart:convert';
import 'dart:ffi';
import 'dart:io';

final _native = DynamicLibrary.open(
  File(Platform.resolvedExecutable).uri
      .resolve(
        Platform.isMacOS
            ? '../Frameworks/libpilot_host.dylib'
            : 'pilot_windows.dll',
      )
      .toFilePath(),
);

Map<String, dynamic> nativeRequest(
  String symbol,
  String op, [
  Map<String, Object?> fields = const {},
]) {
  final call = _native
      .lookupFunction<
        Pointer<Uint8> Function(Int32, Pointer<Uint8>, UintPtr),
        Pointer<Uint8> Function(int, Pointer<Uint8>, int)
      >(symbol);
  final bytes = utf8.encode(jsonEncode({'op': op, ...fields}));
  final input = call(0, nullptr, bytes.length);
  if (input == nullptr) throw StateError('invalid');
  input.asTypedList(bytes.length).setAll(0, bytes);
  bytes.fillRange(0, bytes.length, 0);
  final result = call(1, input, bytes.length);
  if (result == nullptr) throw StateError('transfer');
  try {
    int length = 0;
    while (result[length] != 0) {
      length++;
    }
    return jsonDecode(utf8.decode(result.asTypedList(length)))
        as Map<String, dynamic>;
  } finally {
    call(2, result, 0);
  }
}
