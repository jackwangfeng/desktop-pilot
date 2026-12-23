// Mac viewer sampler for marker.c. --self-test never opens a display.
// Capture the composited screen with the cursor excluded. No pixels are saved.
import AppKit
import ScreenCaptureKit

private struct Marker {
  let x, y, remote: Int
  let step: Double

  func matches(_ initial: Marker) -> Bool {
    abs(step - initial.step) < 0.6 && abs(y - initial.y) <= 3
      && abs(Double(x - initial.x) - Double(remote - initial.remote) * initial.step / 32) <= 5
  }
}

private struct Raster {
  let data: UnsafePointer<UInt32>
  let w, h, pitch: Int

  func color(_ x: Int, _ y: Int) -> Int {
    let c = data[y * pitch + x]
    let r = (c >> 16) & 255
    let g = (c >> 8) & 255
    let b = c & 255
    if r > 155 && g > 155 && b > 155 { return 1 }
    if r < 100 && g < 100 && b < 100 { return 0 }
    if b > 140 && r < 140 && g < 145 { return 2 }
    if r > 155 && g < 135 && b < 135 { return 3 }
    if g > 140 && r < 140 && b < 145 { return 4 }
    return -1
  }

  func scan(_ y: Int) -> Marker? {
    guard w >= 500, y >= 0 && y < h else { return nil }
    for x in 16..<(w - 378) where color(x, y) == 3 && color(x - 1, y) != 3 && color(x - 12, y) == 2
    {
      // The last white stripe begins seven stripe widths after the red one.
      // Find its preceding red edge instead, as the first data bit may be white.
      var start = x + 1
      while start < x + 47 && color(start, y) == 3 { start += 1 }
      let approx = start - x
      guard (17...46).contains(approx) else { continue }
      var end = x + Int(Double(approx) * 6.5)
      while end < x + 320 && color(end, y) != 3 { end += 1 }
      while end < x + 320 && color(end, y) == 3 { end += 1 }
      let step = Double(end - x) / 7
      func mid(_ i: Int) -> Int { x + Int((Double(i) + 0.5) * step) }
      let bottom = y + Int(step * 50 / 32)
      guard (17.5...44.5).contains(step), mid(20) < w, bottom < h else { continue }
      let code = [3, 4, 2, 1, 2, 4, 3, 1]
      guard
        code.indices.allSatisfy({
          color(mid($0), y) == code[$0] && color(mid($0), bottom) == code[$0]
        })
      else { continue }
      var remote = 0
      for i in 0..<13 {
        let a = color(mid(i + 8), y)
        let b = color(mid(i + 8), bottom)
        guard (a == 0 || a == 1) && b == 1 - a else { return nil }
        remote |= a << i
      }
      return Marker(x: x, y: y, remote: remote, step: step)
    }
    return nil
  }

  func find() -> Marker? {
    for y in stride(from: 60, to: h, by: 4) {
      if let first = scan(y), let middle = scan(y + Int(first.step * 0.65)),
        first.x == middle.x, middle.remote == first.remote
      {
        return middle
      }
    }
    return nil
  }
}

private func selfTest() {
  let w = 1920
  let h = 220
  for scale in [0.625, 0.75, 1.0, 1.25] {
    func fixture(_ offset: Int, _ source: Int, corrupt: Bool = false) -> Marker? {
      var data = [UInt32](repeating: 0, count: w * h)
      let rgb: [UInt32] = [
        0xff0000, 0x00ff00, 0x0000ff, 0xffffff, 0x0000ff, 0x00ff00, 0xff0000, 0xffffff,
      ]
      for y in 0..<Int(100 * scale) {
        for dx in -16..<Int(672 * scale) {
          let i = dx < 0 ? -1 : Int(Double(dx) / scale) / 32
          let white =
            i >= 8 && ((source >> (i - 8)) & 1 != 0) != (Double(y) >= 50 * scale && !corrupt)
          data[(70 + y) * w + offset + dx] = i < 0 ? 255 : i < 8 ? rgb[i] : white ? 0xffffff : 0
        }
      }
      return data.withUnsafeBufferPointer {
        Raster(data: $0.baseAddress!, w: w, h: h, pitch: w).find()
      }
    }
    let origin = fixture(260, 240)!
    precondition(fixture(260 + Int(400 * scale), 640)!.matches(origin))
    precondition(!fixture(440, 240)!.matches(origin))
    precondition(fixture(260, 240, corrupt: true) == nil)
  }
  print("PASS scaled markers, source-confirmed motion, stale translation and corrupt code")
}

private func now() -> Double { ProcessInfo.processInfo.systemUptime * 1000 }
private enum Problem: Error { case target, permission, marker, interrupted, timing, capture }

private final class Samples: NSObject, SCStreamOutput, SCStreamDelegate {
  private let lock = NSLock()
  private var last: Marker?
  private var row: Int?
  private var stopped = false
  private var serial = 0

  func stream(_ stream: SCStream, didStopWithError error: Error) {
    lock.lock()
    stopped = true
    lock.unlock()
  }

  func stream(
    _ stream: SCStream, didOutputSampleBuffer sample: CMSampleBuffer, of type: SCStreamOutputType
  ) {
    guard type == .screen,
      let info = CMSampleBufferGetSampleAttachmentsArray(sample, createIfNecessary: false)
        as? [[SCStreamFrameInfo: Any]],
      let status = info.first?[.status] as? Int,
      status != SCFrameStatus.idle.rawValue
    else { return }
    var marker: Marker?
    if status == SCFrameStatus.complete.rawValue, let buffer = sample.imageBuffer,
      CVPixelBufferLockBaseAddress(buffer, .readOnly) == kCVReturnSuccess
    {
      defer { CVPixelBufferUnlockBaseAddress(buffer, .readOnly) }
      if let p = CVPixelBufferGetBaseAddress(buffer) {
        let image = Raster(
          data: p.assumingMemoryBound(to: UInt32.self), w: CVPixelBufferGetWidth(buffer),
          h: CVPixelBufferGetHeight(buffer), pitch: CVPixelBufferGetBytesPerRow(buffer) / 4)
        marker = row.map { image.scan($0) } ?? image.find()
        if let marker { row = marker.y }
      }
    }
    lock.lock()
    last = marker
    serial += 1
    lock.unlock()
  }

  func snapshot() throws -> (Marker?, Int) {
    lock.lock()
    defer { lock.unlock() }
    if stopped { throw Problem.capture }
    return (last, serial)
  }
}

private struct Target {
  let pid: pid_t
  let bundle: String
  let id: CGWindowID
  func owns(_ start: CGPoint) -> Bool {
    guard let front = NSWorkspace.shared.frontmostApplication,
      front.processIdentifier == pid, front.bundleIdentifier == bundle,
      let windows = CGWindowListCopyWindowInfo(
        [.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]]
    else { return false }
    let path = CGRect(x: start.x - 2, y: start.y - 2, width: 505, height: 5)
    for window in windows {
      guard let bounds = window[kCGWindowBounds as String] as? NSDictionary,
        let rect = CGRect(dictionaryRepresentation: bounds), rect.intersects(path)
      else { continue }
      return window[kCGWindowOwnerPID as String] as? pid_t == pid
        && window[kCGWindowNumber as String] as? CGWindowID == id && rect.contains(path)
    }
    return false
  }
}

private func post(_ type: CGEventType, _ point: CGPoint) throws {
  guard
    let event = CGEvent(
      mouseEventSource: nil, mouseType: type, mouseCursorPosition: point, mouseButton: .left)
  else {
    throw Problem.interrupted
  }
  event.post(tap: .cghidEventTap)
}

private func trial(_ target: Target, _ samples: Samples) throws -> [String] {
  guard let initial = try samples.snapshot().0 else { throw Problem.marker }
  let origin = CGPoint(x: initial.x + Int(initial.step / 2), y: initial.y)
  guard target.owns(origin),
    initial.x + Int(21 * initial.step) + 500 < Int(CGDisplayBounds(CGMainDisplayID()).width),
    [
      CGEventType.mouseMoved, .leftMouseDragged, .rightMouseDragged, .leftMouseDown, .leftMouseUp,
      .rightMouseDown, .rightMouseUp, .keyDown, .keyUp, .scrollWheel, .flagsChanged,
    ].allSatisfy(
      { CGEventSource.secondsSinceLastEventType(.combinedSessionState, eventType: $0) >= 3 }),
    !CGEventSource.buttonState(.combinedSessionState, button: .left)
  else { throw Problem.target }
  let cancelled = DispatchSemaphore(value: 0)
  signal(SIGINT, SIG_IGN)
  signal(SIGTERM, SIG_IGN)
  let signals = [SIGINT, SIGTERM].map { code -> DispatchSourceSignal in
    let source = DispatchSource.makeSignalSource(signal: code, queue: .global())
    source.setEventHandler { cancelled.signal() }
    source.resume()
    return source
  }
  defer { signals.forEach { $0.cancel() } }
  try post(.mouseMoved, origin)
  Thread.sleep(forTimeInterval: 0.3)
  var last = origin
  func safe() -> Bool {
    guard let cursor = CGEvent(source: nil)?.location else { return false }
    return cancelled.wait(timeout: .now()) == .timedOut && abs(cursor.x - last.x) <= 2
      && abs(cursor.y - last.y) <= 2 && target.owns(origin)
      && !CGEventSource.keyState(.combinedSessionState, key: 53)
  }
  guard safe(), let check = try samples.snapshot().0, abs(check.x - initial.x) <= 2,
    check.remote == initial.remote, !CGEventSource.buttonState(.combinedSessionState, button: .left)
  else { throw Problem.marker }
  var lines = ["marker 0 \(initial.x) \(initial.y) \(initial.step)"]
  let zero = now()
  var down = false
  defer { if down { try? post(.leftMouseUp, CGEvent(source: nil)?.location ?? last) } }
  try post(.leftMouseDown, origin)
  down = true
  var i = 0
  var missingSince: Double?
  var serial = -1
  while now() - zero < 2250 {
    let t = now() - zero
    let (mark, frame) = try samples.snapshot()
    if let mark, mark.matches(initial) {
      missingSince = nil
      // Position comes from the source code, never a local prediction.
      let confirmed =
        initial.x + Int((Double(mark.remote - initial.remote) * initial.step / 32).rounded())
      lines.append("seen \(t) \(confirmed) \(frame)")
    } else {
      if missingSince == nil { missingSince = t }
      lines.append("seen \(t) -1 \(frame)")
      if t - (missingSince ?? t) > 70 { throw Problem.marker }
    }
    if down && t >= Double(140 + 8 * i) {
      guard safe(), CGEventSource.buttonState(.combinedSessionState, button: .left) else {
        throw Problem.interrupted
      }
      guard now() - zero < Double(148 + 8 * i) else { throw Problem.timing }
      last = CGPoint(x: Int(origin.x) + (100 - abs(100 - i)) * 5, y: initial.y)
      try post(.leftMouseDragged, last)
      lines.append("input \(now()-zero) \(Int(last.x))")
      if i == 200 {
        try post(.leftMouseUp, last)
        down = false
        lines.append("up \(now()-zero) \(Int(last.x))")
      }
      i += 1
    }
    serial = frame
    Thread.sleep(forTimeInterval: 0.0015)
  }
  guard i == 201, serial > 1 else { throw Problem.interrupted }
  return lines
}

@main struct Scanner {
  static func main() async {
    do { try await run() } catch {
      FileHandle.standardError.write(Data("Trial aborted: \(error)\n".utf8))
      exit(1)
    }
  }

  static func run() async throws {
    let args = CommandLine.arguments
    if args.count == 2 && args[1] == "--self-test" {
      selfTest()
      return
    }
    if args.count == 3, args[1] == "--targets", let pid = pid_t(args[2]),
      let bundle = NSRunningApplication(processIdentifier: pid)?.bundleIdentifier,
      let windows = CGWindowListCopyWindowInfo(
        [.optionOnScreenOnly, .excludeDesktopElements],
        kCGNullWindowID) as? [[String: Any]]
    {
      for entry in windows where entry[kCGWindowOwnerPID as String] as? pid_t == pid {
        if let id = entry[kCGWindowNumber as String] as? CGWindowID {
          print(pid, bundle, id)
        }
      }
      return
    }
    guard args.count == 5, args[1] == "--run", let pid = pid_t(args[2]), pid > 0,
      let id = CGWindowID(args[4]), id > 0, !args[3].isEmpty
    else { throw Problem.target }
    guard CGPreflightScreenCaptureAccess(), CGPreflightPostEventAccess(), AXIsProcessTrusted()
    else { throw Problem.permission }
    let target = Target(pid: pid, bundle: args[3], id: id)
    let displayID = CGMainDisplayID()
    let bounds = CGDisplayBounds(displayID)
    let content = try await SCShareableContent.excludingDesktopWindows(
      true, onScreenWindowsOnly: true)
    guard let display = content.displays.first(where: { $0.displayID == displayID }),
      content.windows.contains(where: {
        $0.windowID == id && $0.owningApplication?.processID == pid && bounds.contains($0.frame)
      })
    else { throw Problem.target }
    let config = SCStreamConfiguration()
    config.width = Int(bounds.width)
    config.height = Int(bounds.height)
    config.pixelFormat = kCVPixelFormatType_32BGRA
    config.showsCursor = false
    config.minimumFrameInterval = CMTime(value: 1, timescale: 60)
    let samples = Samples()
    let stream = SCStream(
      filter: SCContentFilter(display: display, excludingWindows: []), configuration: config,
      delegate: samples)
    try stream.addStreamOutput(
      samples, type: .screen, sampleHandlerQueue: DispatchQueue(label: "marker"))
    try await stream.startCapture()
    do {
      try await Task.sleep(nanoseconds: 4_000_000_000)
      let result = try await Task.detached { try trial(target, samples) }.value
      try await stream.stopCapture()
      for line in result { print(line) }
    } catch {
      try? await stream.stopCapture()
      throw error
    }
  }
}
