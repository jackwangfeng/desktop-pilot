import Cocoa
import CryptoKit
import ScreenCaptureKit

// Local opt-in. No image, window title or message leaves this observer.
@MainActor final class ChatWindows {
  private let base = FileManager.default.homeDirectoryForCurrentUser
    .appendingPathComponent(".local/lib/dp-chat")
  private var hashes = [Int: SHA256.Digest]()
  private var counts = [Int: Int]()
  private var selection = Data()

  private func geometry() -> [String: Any] {
    // Only publish geometry. Do not collect window titles or accessibility contents.
    let apps = NSRunningApplication.runningApplications(
      withBundleIdentifier: "com.tencent.xinWeChat")
    let pids = Set(apps.map { Int($0.processIdentifier) })
    let foreground =
      NSWorkspace.shared.frontmostApplication?.bundleIdentifier == "com.tencent.xinWeChat"
    let list =
      CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)
      as? [[String: Any]] ?? []
    let dock = Set(
      NSRunningApplication.runningApplications(withBundleIdentifier: "com.apple.dock").map {
        Int($0.processIdentifier)
      })
    var blockers = [CGRect]()
    var output = [[String: Any]]()
    for w in list {
      guard let pid = w[kCGWindowOwnerPID as String] as? Int,
        let id = w[kCGWindowNumber as String] as? Int,
        let b = w[kCGWindowBounds as String] as? [String: NSNumber],
        let r = CGRect(dictionaryRepresentation: b as CFDictionary),
        (w[kCGWindowAlpha as String] as? Double ?? 1) > 0
      else { continue }
      if pids.contains(pid), w[kCGWindowLayer as String] as? Int == 0 {
        let tab = CGPoint(x: r.minX + 90, y: r.minY + 17)
        output.append([
          "id": id, "pid": pid, "x": Int(r.minX), "y": Int(r.minY),
          "width": Int(r.width), "height": Int(r.height),
          "tab": !blockers.contains { $0.contains(tab) },
          "clear": !blockers.contains { $0.intersects(r.insetBy(dx: 5, dy: 5)) },
        ])
      }
      if dock.contains(pid), w["kCGWindowLayer"] as? Int == 20,
        NSScreen.screens.contains(where: { $0.frame.size == r.size })
      {
        continue
      }
      if (w[kCGWindowLayer as String] as? Int ?? 0) >= 0 { blockers.append(r) }
    }

    return ["windows": output, "foreground": foreground]
  }

  private nonisolated static func digest(_ w: SCWindow, _ row: [Int]) async throws -> SHA256.Digest?
  {
    let cfg = SCStreamConfiguration()
    cfg.width = row[2]
    cfg.height = row[3]
    cfg.showsCursor = false
    cfg.ignoreShadowsSingleWindow = true
    cfg.ignoreGlobalClipSingleWindow = true
    cfg.includeChildWindows = false
    let filter = SCContentFilter(desktopIndependentWindow: w)
    guard
      let image = try? await SCScreenshotManager.captureImage(
        contentFilter: filter, configuration: cfg),
      let crop = image.cropping(to: CGRect(x: 7, y: 80, width: row[2] - 14, height: row[4] - 80)),
      let ctx = CGContext(
        data: nil, width: crop.width, height: crop.height, bitsPerComponent: 8,
        bytesPerRow: crop.width * 4, space: CGColorSpaceCreateDeviceRGB(),
        bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue),
      let ptr = ctx.data
    else { return nil }
    ctx.draw(crop, in: CGRect(x: 0, y: 0, width: crop.width, height: crop.height))
    let digest = SHA256.hash(data: Data(bytes: ptr, count: crop.width * crop.height * 4))

    return digest
  }

  static func parse(_ data: Data) -> [[Int]]? {
    guard data.count <= 8192,
      let rows = try? JSONDecoder().decode([[Int]].self, from: data),
      (1...24).contains(rows.count),
      rows.allSatisfy({
        $0.count == 5 && $0[0] > 0 && $0[1] > 0 && (200...4096).contains($0[2])
          && (200...4096).contains($0[3]) && $0[4] > 80 && $0[4] < $0[3]
      }),
      Set(rows.map { $0[1] }).count == rows.count
    else { return nil }
    return rows
  }

  private func configured() -> Data? {
    let input = base.appendingPathComponent("selection.json")
    guard
      let lease = try? base.appendingPathComponent("lease")
        .resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate,
      (0..<120).contains(Date().timeIntervalSince(lease)),
      let size = try? input.resourceValues(forKeys: [.fileSizeKey]).fileSize, size <= 8192
    else { return nil }
    return try? Data(contentsOf: input)
  }

  func run(allowed: @escaping @MainActor () -> Bool) async {
    let output = base.appendingPathComponent("signals.json")
    while !Task.isCancelled {
      var delay: UInt64 = 2_000_000_000
      if allowed(), let config = configured(), let rows = Self.parse(config),
        CGPreflightScreenCaptureAccess()
      {
        if config != selection {
          selection = config
          hashes.removeAll()
          counts.removeAll()
        }
        let content = try? await SCShareableContent.excludingDesktopWindows(
          true, onScreenWindowsOnly: true)
        var observed = [String: Int]()
        for row in rows {
          guard !Task.isCancelled, allowed() else { break }
          let id = row[1]
          guard let w = content?.windows.first(where: { Int($0.windowID) == id }),
            let app = w.owningApplication, app.bundleIdentifier == "com.tencent.xinWeChat",
            Int(app.processID) == row[0], Int(w.frame.width) == row[2],
            Int(w.frame.height) == row[3],
            let digest = try? await Self.digest(w, row)
          else { continue }
          if hashes[id] != digest {
            hashes[id] = digest
            counts[id, default: 0] += 1
          }
          observed[String(id)] = counts[id]
        }
        if !Task.isCancelled, allowed(), configured() == config {
          var info = geometry()
          info["state"] = "running"
          info["hostPID"] = ProcessInfo.processInfo.processIdentifier
          info["at"] = Date().timeIntervalSince1970
          info["counts"] = observed
          if let json = try? JSONSerialization.data(withJSONObject: info) {
            try? json.write(to: output, options: .atomic)
          }
          delay = 350_000_000
        }
      }
      try? await Task.sleep(nanoseconds: delay)
    }
  }
}
