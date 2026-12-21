import AppKit
import ApplicationServices

@MainActor enum DesktopWindows {
  static func visible() throws -> [Object] {
    guard AXIsProcessTrusted(), CGPreflightScreenCaptureAccess(),
      let rows = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements],
        kCGNullWindowID) as? [Object]
    else { throw PilotError.stopped }
    return rows.compactMap { w in
      guard let pid = w[kCGWindowOwnerPID as String] as? Int32, pid != getpid(),
        let id = w[kCGWindowNumber as String] as? UInt32, id > 0,
        w[kCGWindowLayer as String] as? Int == 0,
        let bounds = w[kCGWindowBounds as String] as? NSDictionary,
        let box = CGRect(dictionaryRepresentation: bounds)?.integral,
        box.width > 0, box.height > 0
      else { return nil }
      let name = w[kCGWindowName as String] as? String ?? ""
      return ["pid": pid, "xid": id, "title": name,
              "app": w[kCGWindowOwnerName as String] as? String ?? "",
              "rect": [Int(box.minX), Int(box.minY), Int(box.width), Int(box.height)],
              "fits": box.width <= 1600 && box.height <= 1200]
    }
  }

  static var scope: WindowScope {
    WindowScope(name: "desktop", list: visible) { id in
      guard let row = try visible().first(where: { $0["xid"] as? UInt32 == id }),
        let pid = row["pid"] as? Int32, let title = row["title"] as? String
      else { throw PilotError.stopped }
      return try AXTarget(pid: pid, windowID: id, title: title)
    }
  }
}
