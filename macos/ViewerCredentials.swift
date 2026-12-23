import Foundation
import Security

// Use the user's login keychain. Never send invitations or credentials to disk
// through Flutter preferences. The account is the canonical endpoint or relay ID.
private func credentialRequest(_ request: [String: Any]) -> [String: Any]? {
    guard let target = request["target"] as? String, (1...32).contains(target.utf8.count),
          target.utf8.allSatisfy({ (48...57).contains($0) || $0 == 46 || $0 == 58 })
    else { return nil }
    let query: [String: Any] = [
        kSecClass as String: kSecClassGenericPassword,
        kSecAttrService as String: "DesktopPilot/Viewer",
        kSecAttrAccount as String: target,
    ]
    switch request["op"] as? String {
    case "read":
        var lookup = query
        lookup[kSecReturnData as String] = true
        lookup[kSecMatchLimit as String] = kSecMatchLimitOne
        var result: CFTypeRef?
        let status = SecItemCopyMatching(lookup as CFDictionary, &result)
        if status == errSecItemNotFound { return [:] }
        guard status == errSecSuccess, let data = result as? Data,
              let record = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
        else { return nil }
        return ["record": record]
    case "write":
        guard let record = request["record"] as? [String: Any],
              let data = try? JSONSerialization.data(withJSONObject: record) else { return nil }
        let values = [kSecValueData as String: data]
        var status = SecItemUpdate(query as CFDictionary, values as CFDictionary)
        if status == errSecItemNotFound {
            var item = query
            item[kSecValueData as String] = data
            item[kSecAttrLabel as String] = "DesktopPilot · \(target)"
            status = SecItemAdd(item as CFDictionary, nil)
        }
        return status == errSecSuccess ? [:] : nil
    case "delete":
        let status = SecItemDelete(query as CFDictionary)
        return status == errSecSuccess || status == errSecItemNotFound ? [:] : nil
    default: return nil
    }
}

// Same allocate/consume/release protocol as dp_settings, invoked off the UI thread.
@_cdecl("dp_credentials")
public func dpCredentials(_ op: Int32, _ buffer: UnsafeMutableRawPointer?, _ count: Int) -> UnsafeMutableRawPointer? {
    if op == 2 {
        if let buffer { memset(buffer, 0, strlen(buffer.assumingMemoryBound(to: CChar.self))) }
        free(buffer)
        return nil
    }
    guard (1...65536).contains(count) else { return nil }
    if op == 0 { return malloc(count) }
    guard op == 1, let buffer else { return nil }
    defer { memset(buffer, 0, count); free(buffer) }
    guard let request = try? JSONSerialization.jsonObject(with: Data(bytes: buffer, count: count)) as? [String: Any],
          let response = credentialRequest(request),
          let data = try? JSONSerialization.data(withJSONObject: response),
          let output = calloc(data.count + 1, 1) else { return nil }
    data.copyBytes(to: output.assumingMemoryBound(to: UInt8.self), count: data.count)
    return output
}
