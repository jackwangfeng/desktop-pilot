import AppKit
import ApplicationServices
import ScreenCaptureKit
import VideoToolbox
import Carbon.HIToolbox

// Keep at most one complete surface. The capture queue never waits for
// compression, a slower receiver, or a main-actor rendering callback.
private final class LatestSurface: NSObject, SCStreamOutput, SCStreamDelegate, @unchecked Sendable {
  private let mutex = NSLock()
  private var last: CVPixelBuffer?
  private var stopped = false
  private var updated = 0.0

  func stream(_ stream: SCStream, didStopWithError error: Error) {
    mutex.lock(); defer { mutex.unlock() }
    stopped = true
    last = nil
  }

  func stream(_ stream: SCStream, didOutputSampleBuffer sample: CMSampleBuffer,
              of type: SCStreamOutputType) {
    guard type == .screen, sample.isValid,
      let attachments = CMSampleBufferGetSampleAttachmentsArray(sample, createIfNecessary: false)
        as? [[SCStreamFrameInfo: Any]],
      let status = attachments.first?[.status] as? Int,
      let state = SCFrameStatus(rawValue: status) else { return }
    mutex.lock(); defer { mutex.unlock() }
    guard !stopped else { return }
    if state == .complete, let image = sample.imageBuffer {
      last = image
      updated = ProcessInfo.processInfo.systemUptime
    } else if state != .idle {
      last = nil
    }
  }

  func newest() throws -> CVPixelBuffer? {
    mutex.lock(); defer { mutex.unlock() }
    if stopped { throw PilotError.unstable_window }
    return ProcessInfo.processInfo.systemUptime - updated < 1 ? last : nil
  }
}

/// Pixel-only target pinned to one display at the time sharing begins.
@MainActor final class DesktopTarget: Target {
  struct Display: Equatable {
    let id: CGDirectDisplayID
    let bounds: CGRect
    let vendor: UInt32
    let model: UInt32
    let serial: UInt32
    let rotation: Double
    let pixelWidth: Int
    let pixelHeight: Int

    let primary: Bool
    var label: String {
      let name = primary ? "主显示器" : "副显示器"
      return "\(name) · \(pixelWidth)×\(pixelHeight) · (\(Int(bounds.minX)), \(Int(bounds.minY)))"
    }

    static func available() -> [Display] {
      NSScreen.screens.compactMap { screen in
        guard let number = screen.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? NSNumber
        else { return nil }
        return try? Display(number.uint32Value)
      }
    }

    static func matchesCurrentLayout(_ expected: [Display]) -> Bool {
      let current = available()
      // Fail closed if any screen could not be identified. Dock and menu
      // bar insets (NSScreen.visibleFrame) are not part of the capture area.
      guard !current.isEmpty, current.count == NSScreen.screens.count,
        current.count == expected.count else { return false }
      return current.sorted { $0.id < $1.id } == expected.sorted { $0.id < $1.id }
    }

    private var identity: DPMacOutput {
      DPMacOutput(id: id, vendor: vendor, model: model, serial: serial, primary: primary ? 1 : 0)
    }

    var outputKind: String { String(cString: dp_mac_output_kind(identity)) }

    func replacement(in screens: [Display], singleAtStart: Bool) -> Display? {
      let index = screens.map(\.identity).withUnsafeBufferPointer {
        Int(dp_mac_output_replacement(identity, $0.baseAddress, $0.count, singleAtStart ? 1 : 0))
      }
      return screens.indices.contains(index) ? screens[index] : nil
    }
  }

  private let display: Display
  var sharedBounds: CGRect { display.bounds }
  private var width = 0
  private var height = 0
  private let showCursor: Bool
  private var cachedFilter: SCContentFilter?
  private let drag = DragState()
  private var stream: SCStream?
  private var surface: LatestSurface?
  private var retryStream = 0.0
  private var lastProbe: (Double, CGImage)?
  private var latestImage: (CVPixelBuffer, CGImage)?
  var continuous = false

  func endCapture() {
    let old = stream
    stream = nil
    surface = nil
    latestImage = nil
    lastProbe = nil
    old?.stopCapture(completionHandler: { _ in })
  }

  private func streamed(_ filter: SCContentFilter, _ config: SCStreamConfiguration) async throws -> CGImage? {
    if stream == nil {
      let sink = LatestSurface()
      config.minimumFrameInterval = CMTime(value: 1, timescale: 60)
      config.queueDepth = 3
      config.pixelFormat = kCVPixelFormatType_32BGRA
      config.colorSpaceName = CGColorSpace.sRGB
      let next = SCStream(filter: filter, configuration: config, delegate: sink)
      try next.addStreamOutput(sink, type: .screen,
        sampleHandlerQueue: DispatchQueue(label: "DesktopPilot.screen", qos: .userInteractive))
      surface = sink
      stream = next
      try await next.startCapture()
      guard stream === next else {
        try? await next.stopCapture()
        throw PilotError.stopped
      }
      for _ in 0..<24 {
        if try sink.newest() != nil { break }
        try await Task.sleep(nanoseconds: 5_000_000)
      }
    }
    guard let frame = try surface?.newest() else {
      if let (stamp, image) = lastProbe, ProcessInfo.processInfo.systemUptime - stamp < 1 {
        return image
      }
      return nil
    }
    lastProbe = nil
    if let (prior, image) = latestImage, prior === frame { return image }
    var result: CGImage?
    guard VTCreateCGImageFromCVPixelBuffer(frame, options: nil, imageOut: &result) == noErr,
          let result, result.width == width, result.height == height else {
      throw PilotError.unstable_window
    }
    latestImage = (frame, result)
    return result
  }

  /// Reserve the release event before posting a press, so a disconnect or an
  /// allocation failure cannot leave the button down. The watchdog retains
  /// this small object until release even if the target is deallocated.
  @MainActor final class DragState {
    private var pending: CGEvent?
    private var sink: ((CGEvent) -> Void)?
    private var timer: Task<Void, Never>?
    var position: CGPoint? { pending?.location }

    func arm(_ up: CGEvent, post: @escaping (CGEvent) -> Void) {
      pending = up
      sink = post
      timer?.cancel()
      timer = Task { @MainActor [self] in
        do { try await Task.sleep(nanoseconds: 1_500_000_000) }
        catch { return }
        if !Task.isCancelled { release() }
      }
    }

    func release(at point: CGPoint? = nil) {
      timer?.cancel()
      timer = nil
      guard let up = pending, let post = sink else { return }
      pending = nil
      sink = nil
      if let point { up.location = point }
      up.timestamp = DispatchTime.now().uptimeNanoseconds
      post(up)
    }
  }

  func releaseInput() { drag.release() }
  func forViewer() throws -> DesktopTarget {
    try DesktopTarget(display: display, showCursor: showCursor)
  }

  init(display current: Display, showCursor: Bool) throws {
    self.showCursor = showCursor
    guard CGPreflightScreenCaptureAccess() else { throw PilotError.read_only }
    guard try Display(current.id) == current else { throw PilotError.unstable_window }
    let bounds = current.bounds
    guard bounds.width >= 2, bounds.height >= 2 else { throw PilotError.unsupported_window_size }
    display = current
    setHD(false)
  }

  static func resolution(_ source: CGSize, hd: Bool, quality: Int? = nil) -> (Int,Int) {
    let limit: CGSize
    switch hd ? quality : nil {
    case 720: limit = CGSize(width:1280, height:720)
    case 1080: limit = CGSize(width:1920, height:1080)
    case 1440: limit = CGSize(width:2560, height:1440)
    case 2160: limit = CGSize(width:3840, height:2160)
    default: limit = hd ? CGSize(width:2560, height:1600) : CGSize(width:1600, height:1200)
    }
    let scale = min(1, limit.width / source.width, limit.height / source.height)
    return (max(2, Int((source.width * scale).rounded())),
            max(2, Int((source.height * scale).rounded())))
  }

  func setHD(_ enabled: Bool, quality: Int? = nil) {
    let source = enabled ? CGSize(width: display.pixelWidth, height: display.pixelHeight)
                         : display.bounds.size
    let size = Self.resolution(source, hd: enabled, quality: quality)
    if size != (width, height) { endCapture() }
    (width, height) = size
  }

  // Count logical desktop points in the menu; Retina capture works in pixels.
  struct Mode {
    let native: CGDisplayMode
    var size: [Int] { [native.width, native.height] }
    var pixels: [Int] { [native.pixelWidth, native.pixelHeight] }
    func matches(_ other: Mode) -> Bool {
      native.ioDisplayModeID == other.native.ioDisplayModeID && size == other.size &&
        pixels == other.pixels && native.refreshRate == other.native.refreshRate
    }
  }

  // One viewer owns the change. Preserve the exact scale and refresh rate,
  // and never undo a later local change or configure a replacement monitor.
  struct ModeChange {
    fileprivate let screen: Display
    fileprivate let original: Mode
    fileprivate let applied: Mode

    fileprivate func owns(_ current: Display, _ mode: Mode) -> Bool {
      current.id == screen.id && current.vendor == screen.vendor && current.model == screen.model &&
        current.serial == screen.serial && current.rotation == screen.rotation && applied.matches(mode)
    }

    @MainActor @discardableResult func restore() -> Bool {
      guard let current = try? Display(screen.id), let mode = CGDisplayCopyDisplayMode(screen.id),
        owns(current, Mode(native: mode)), CGDisplayIsInMirrorSet(screen.id) == 0
      else { return false }
      return CGDisplaySetDisplayMode(screen.id, original.native, nil) == .success
    }
  }

  private var catalog: [Mode]?
  static func availableModes(_ id: CGDirectDisplayID, current now: Mode) -> [Mode] {
    var result = [now]
    if CGDisplayIsInMirrorSet(id) == 0,
      let all = CGDisplayCopyAllDisplayModes(id, nil) as? [CGDisplayMode] {
      // Prefer the same backing scale, then the closest refresh rate.
      func rank(_ mode: CGDisplayMode) -> (Int, Double) {
        let sameScale = mode.pixelWidth * now.native.width == now.native.pixelWidth * mode.width
        return (sameScale ? 0 : 1, abs(mode.refreshRate - now.native.refreshRate))
      }
      for mode in all.sorted(by: { rank($0) < rank($1) }) where mode.isUsableForDesktopGUI() {
        let item = Mode(native: mode)
        if item.size.allSatisfy({ (2...8192).contains($0) }) && !result.contains(where: { $0.size == item.size }) {
          result.append(item)
          if result.count == 64 { break }
        }
      }
    }
    return result
  }

  func modeInfo(_ change: inout ModeChange?) -> Object? {
    guard let mode = CGDisplayCopyDisplayMode(display.id) else { return nil }
    let now = Mode(native: mode)
    if change?.owns(display, now) != true { change = nil }
    guard now.size.allSatisfy({ (2...8192).contains($0) }) else { return nil }
    if catalog?.first?.matches(now) != true {
      catalog = Self.availableModes(display.id, current: now)
    }
    guard let catalog else { return nil }
    return Self.modePacket(display, current: now, original: change?.original.size ?? now.size, catalog: catalog)
  }

  static func modePacket(_ display: Display, current now: Mode, original: [Int], catalog: [Mode]) -> Object {
    var sizes = catalog.map(\.size)
    if !sizes.contains(original) {
      if sizes.count >= 64 { sizes.removeLast() }
      sizes.append(original)
    }
    var result: Object = ["output": display.outputKind, "current": now.size, "original": original, "modes": sizes]
    if now.size != now.pixels { result["pixels"] = now.pixels }
    return result
  }

  func switchMode(_ event: Object, change: inout ModeChange?) throws -> Bool {
    try verify()
    guard CGDisplayIsInMirrorSet(display.id) == 0,
      let mode = CGDisplayCopyDisplayMode(display.id),
      let catalog, catalog.first?.matches(Mode(native:mode)) == true
    else { throw PilotError.stale_image }
    let now = Mode(native:mode)
    if change?.owns(display, now) != true { change = nil }
    releaseInput()
    if event["restore"] as? Bool == true && event.count == 2 {
      guard let active = change else { return false }
      guard active.restore() else { throw PilotError.invalid_action }
      change = nil
      return true
    }
    guard event.count == 3, let width = event["width"] as? Int, let height = event["height"] as? Int,
      let next = catalog.first(where: { $0.size == [width, height] }) else { throw PilotError.invalid_action }
    if next.size == now.size { return false }
    let original = change?.original ?? now
    let requested = next.size == original.size ? original : next
    guard CGDisplaySetDisplayMode(display.id, requested.native, nil) == .success else {
      throw PilotError.invalid_action
    }
    change = requested.matches(original) ? nil :
      ModeChange(screen: display, original: original, applied: requested)
    return true
  }

  private func verify() throws {
    guard CGPreflightScreenCaptureAccess(), try Display(display.id) == display else { throw PilotError.unstable_window }
  }

  func info() throws -> Object {
    try verify()
    return ["xid": Int(display.id), "title": display.primary ? "主显示器" : "副显示器", "rect": [0, 0, width, height]]
  }

  func snapshot() throws -> Object {
    ["window": try info(), "controls": [Object]()]
  }

  func act(_ id: String, op: String, value: String?) throws {
    throw PilotError.invalid_action
  }

  // AppKit's hotspot uses logical points measured from the upper left.
  // Drawing the source CGImage into an unflipped bitmap preserves its row order.
  static func cursorPacket(_ cursor: NSCursor?) -> [Any]? {
    guard let cursor else { return nil }
    let image = cursor.image
    let size = image.size
    let hot = cursor.hotSpot
    guard size.width.isFinite, size.height.isFinite, size.width > 0, size.height > 0,
      hot.x >= 0, hot.y >= 0, hot.x < size.width, hot.y < size.height,
      let source = image.cgImage(forProposedRect: nil, context: nil, hints: nil),
      let space = CGColorSpace(name: CGColorSpace.sRGB)
    else { return nil }
    let scale = min(1, 96 / max(size.width, size.height))
    let w = max(1, Int((size.width * scale).rounded()))
    let h = max(1, Int((size.height * scale).rounded()))
    let flags = CGImageAlphaInfo.premultipliedFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue
    guard let ctx = CGContext(data: nil, width: w, height: h, bitsPerComponent: 8,
      bytesPerRow: 4 * w, space: space, bitmapInfo: flags), let pixels = ctx.data
    else { return nil }
    ctx.setBlendMode(.copy)
    ctx.interpolationQuality = .high
    ctx.draw(source, in: CGRect(x: 0, y: 0, width: w, height: h))
    let bytes = withExtendedLifetime(ctx) { Data(bytes: pixels, count: 4 * w * h) }
    let hotX = min(w - 1, Int((hot.x * scale).rounded()))
    let hotY = min(h - 1, Int((hot.y * scale).rounded()))
    return [w, h, hotX, hotY, bytes.base64EncodedString()]
  }

  func cursorPacket() -> [Any]? {
    guard !showCursor else { return nil }
    return Self.cursorPacket(NSCursor.currentSystem)
  }

  func grab() async throws -> CGImage {
    try verify()
    let filter: SCContentFilter
    if let cachedFilter {
      filter = cachedFilter
    } else {
      let content = try await SCShareableContent.excludingDesktopWindows(
        false, onScreenWindowsOnly: true)
      guard let screen = content.displays.first(where: { $0.displayID == display.id }),
        screen.frame == display.bounds else { throw PilotError.unstable_window }
      filter = SCContentFilter(display: screen, excludingWindows: [])
      cachedFilter = filter
    }
    let config = SCStreamConfiguration()
    config.width = width
    config.height = height
    config.showsCursor = showCursor
    if continuous && ProcessInfo.processInfo.systemUptime >= retryStream {
      do {
        if let image = try await streamed(filter, config) {
          try verify()
          return image
        }
        // A still desktop may stop producing frames. Recheck it once
        // instead of returning a stale surface forever.
        lastProbe = nil
      } catch {
        endCapture()
        retryStream = ProcessInfo.processInfo.systemUptime + 3
      }
    }
    try verify()
    let image: CGImage
    do {
      image = try await SCScreenshotManager.captureImage(contentFilter: filter, configuration: config)
    } catch {
      cachedFilter = nil
      throw error
    }
    try verify()
    if stream != nil { lastProbe = (ProcessInfo.processInfo.systemUptime, image) }
    guard image.width == width, image.height == height else {
      throw PilotError.unsupported_window_size
    }
    return image
  }

  // Only enabled, user-selectable keyboard layouts and input modes.
  static func keyboardSources() -> [TISInputSource] {
    let filter: [String: Any] = [
      kTISPropertyInputSourceCategory as String: kTISCategoryKeyboardInputSource!,
      kTISPropertyInputSourceIsEnabled as String: true,
      kTISPropertyInputSourceIsSelectCapable as String: true
    ]
    guard let list = TISCreateInputSourceList(filter as CFDictionary, false)?.takeRetainedValue()
    else { return [] }
    return (list as NSArray).compactMap { item in
      let source = item as! TISInputSource
      guard let ptr = TISGetInputSourceProperty(source,kTISPropertyInputSourceType)
      else { return nil }
      let type = Unmanaged<CFString>.fromOpaque(ptr).takeUnretainedValue() as String
      return type == kTISTypeKeyboardLayout as String || type == kTISTypeKeyboardInputMode as String
        ? source : nil
    }
  }

  private func switchIme() throws {
    let sources = Self.keyboardSources()
    guard sources.count > 1, let current = TISCopyCurrentKeyboardInputSource()?.takeRetainedValue()
    else { throw PilotError.invalid_action }
    let index = sources.firstIndex { CFEqual($0, current) } ?? -1
    guard TISSelectInputSource(sources[(index+1) % sources.count]) == noErr
    else { throw PilotError.invalid_action }
  }

  // USB HID keyboard page to macOS virtual key codes. Never attach a Unicode
  // string here: the selected Mac input method owns composition and candidates.
  private static let physicalKeys: [Int: CGKeyCode] = [
    4:0,5:11,6:8,7:2,8:14,9:3,10:5,11:4,12:34,13:38,14:40,15:37,16:46,
    17:45,18:31,19:35,20:12,21:15,22:1,23:17,24:32,25:9,26:13,27:7,28:16,29:6,
    30:18,31:19,32:20,33:21,34:23,35:22,36:26,37:28,38:25,39:29,
    40:36,41:53,42:51,43:48,44:49,45:27,46:24,47:33,48:30,49:42,
    51:41,52:39,53:50,54:43,55:47,56:44,75:116,78:121,
    84:75,85:67,86:78,87:69,88:76,89:83,90:84,91:85,92:86,93:87,
    94:88,95:89,96:91,97:92,98:82,99:65
  ]

  func remoteInput(_ event: Object) throws {
    do {
      guard AXIsProcessTrusted(), CGPreflightPostEventAccess() else { throw PilotError.read_only }
      try verify()
      if event["kind"] as? String == "pasteText" {
        guard event.count == 2, let text = event["text"] as? String, validClipText(text),
          let state = CGSessionCopyCurrentDictionary() as? [String: Any],
          state["CGSSessionScreenIsLocked"] as? Bool != true,
          state[kCGSessionOnConsoleKey as String] as? Bool == true else { throw PilotError.read_only }
        releaseInput()
        // Do not echo a local paste back through clipboard following.
        let board = NSPasteboard.general
        let item = NSPasteboardItem()
        guard item.setString(text, forType: .string),
          item.setData(Data(), forType: .init("org.nspasteboard.TransientType"))
        else { throw PilotError.invalid_action }
        board.clearContents()
        guard board.writeObjects([item]), board.string(forType: .string) == text else {
          throw PilotError.invalid_action
        }
        try Self.dispatch(["kind":"shortcut","key":"v"], box:display.bounds, width:width, height:height) {
          $0.post(tap: .cghidEventTap)
        }
        return
      }
      if event["kind"] as? String == "switchIme" {
        releaseInput()
        try switchIme()
        return
      }
      try Self.dispatch(event, box: display.bounds, width: width, height: height, drag: drag) {
        $0.post(tap: .cghidEventTap)
      }
    } catch {
      releaseInput()
      throw error
    }
  }

  // Test mapping and down/up pairing without injecting input on the test machine.
  static func dispatch(_ event: Object, box: CGRect, width: Int, height: Int,
                       drag: DragState? = nil, post: @escaping (CGEvent) -> Void) throws {
    guard let kind = event["kind"] as? String else { throw PilotError.invalid_action }
    func integer(_ key: String) throws -> Int {
      guard let n = event[key] as? NSNumber, CFGetTypeID(n) != CFBooleanGetTypeID(),
        let value = Int(n.stringValue) else { throw PilotError.invalid_action }
      return value
    }
    func point(_ xKey: String = "x", _ yKey: String = "y") throws -> CGPoint {
      let x = try integer(xKey)
      let y = try integer(yKey)
      guard (0..<width).contains(x), (0..<height).contains(y) else {
        throw PilotError.invalid_action
      }
      return CGPoint(
        x: box.minX + floor((CGFloat(x) + 0.5) * box.width / CGFloat(width)),
        y: box.minY + floor((CGFloat(y) + 0.5) * box.height / CGFloat(height)))
    }
    func mouse(_ type: CGEventType, _ location: CGPoint, _ button: CGMouseButton = .left)
      throws -> CGEvent
    {
      guard let e = CGEvent(mouseEventSource: nil, mouseType: type,
        mouseCursorPosition: location, mouseButton: button) else { throw PilotError.invalid_action }
      e.flags = []
      return e
    }
    if !["down", "dragMove", "up"].contains(kind) { drag?.release() }
    switch kind {
    case "down", "dragMove", "up":
      guard let drag else { throw PilotError.invalid_action }
      let p = try point()
      if kind == "up" {
        drag.release(at: p)
        return
      }
      let previous = drag.position
      if kind == "dragMove", previous == nil { throw PilotError.invalid_action }
      let up = try mouse(.leftMouseUp, p)
      up.setIntegerValueField(.mouseEventClickState, value: 1)
      let change = try mouse(previous == nil ? .leftMouseDown : .leftMouseDragged, p)
      change.setIntegerValueField(.mouseEventClickState, value: 1)
      drag.arm(up, post: post)
      // Retransmissions and stationary heartbeats extend the lease only.
      if previous != p { post(change) }
    case "second":
      let p = try point()
      let down = try mouse(.leftMouseDown, p)
      let up = try mouse(.leftMouseUp, p)
      down.setIntegerValueField(.mouseEventClickState, value: 2)
      up.setIntegerValueField(.mouseEventClickState, value: 2)
      post(down)
      post(up)
    case "move":
      post(try mouse(.mouseMoved, point()))
    case "click":
      let p = try point()
      let count = try integer("count")
      guard (1...2).contains(count), let button = event["button"] as? String,
        button == "left" || button == "right" else { throw PilotError.invalid_action }
      let left = button == "left"
      let b: CGMouseButton = left ? .left : .right
      for index in 1...count {
        let down = try mouse(left ? .leftMouseDown : .rightMouseDown, p, b)
        let up = try mouse(left ? .leftMouseUp : .rightMouseUp, p, b)
        down.setIntegerValueField(.mouseEventClickState, value: Int64(index))
        up.setIntegerValueField(.mouseEventClickState, value: Int64(index))
        post(down)
        post(up)
      }
    case "drag":
      let origin = try point()
      let destination = try point("toX", "toY")
      let down = try mouse(.leftMouseDown, origin)
      let up = try mouse(.leftMouseUp, destination)
      // Prepare the whole gesture before pressing. No suspension between down and up.
      let steps = try (1...12).map { i -> CGEvent in
        let t = CGFloat(i) / 12
        let s = t * t * (3 - 2 * t)
        return try mouse(.leftMouseDragged, CGPoint(
          x: origin.x + (destination.x - origin.x) * s,
          y: origin.y + (destination.y - origin.y) * s))
      }
      post(down)
      defer { post(up) }
      for step in steps { post(step) }
    case "scroll":
      let p = try point()
      let dy = try integer("dy")
      guard (-600...600).contains(dy), dy != 0,
        let wheel = CGEvent(scrollWheelEvent2Source: nil, units: .pixel, wheelCount: 1,
          wheel1: Int32(-dy), wheel2: 0, wheel3: 0) else { throw PilotError.invalid_action }
      wheel.location = p
      wheel.flags = []
      post(wheel)
    case "text", "key", "shortcut", "physical":
      let navigation: [String: CGKeyCode] = [
        "enter": 36, "backspace": 51, "delete": 117, "tab": 48,
        "left": 123, "right": 124, "up": 126, "down": 125, "escape": 53,
      ]
      let shortcuts: [String: CGKeyCode] = [
        "tab": 48, "a": 0, "c": 8, "v": 9, "x": 7, "z": 6, "s": 1,
        "f": 3, "w": 13, "t": 17, "l": 37, "n": 45, "space": 49,
      ]
      let code: CGKeyCode
      var unicode: [UniChar] = []
      var shifted = false
      if kind == "physical" {
        guard let mapped = Self.physicalKeys[try integer("usage")],
          let shift = event["shift"] as? Bool else { throw PilotError.invalid_action }
        code = mapped
        shifted = shift
      } else if kind == "text" {
        guard let text = event["text"] as? String, (1...32).contains(text.utf8.count),
          text.rangeOfCharacter(from: .controlCharacters.union(.newlines)) == nil
        else { throw PilotError.invalid_action }
        unicode = Array(text.utf16)
        code = 0
      } else {
        let keys = kind == "shortcut" ? shortcuts : navigation
        guard let key = event["key"] as? String, let keyCode = keys[key] else {
          throw PilotError.invalid_action
        }
        code = keyCode
      }
      guard let down = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: true),
        let up = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: false)
      else { throw PilotError.invalid_action }
      down.flags = kind == "shortcut" ? .maskCommand : (shifted ? .maskShift : [])
      up.flags = down.flags
      if !unicode.isEmpty {
        down.keyboardSetUnicodeString(stringLength: unicode.count, unicodeString: unicode)
        up.keyboardSetUnicodeString(stringLength: unicode.count, unicodeString: unicode)
      }
      post(down)
      post(up)
    default: throw PilotError.invalid_action
    }
  }
}


extension DesktopTarget.Display {
  init(_ current: CGDirectDisplayID) throws {
    primary = current == CGMainDisplayID()
    guard CGDisplayIsActive(current) != 0, CGDisplayIsOnline(current) != 0,
      let mode = CGDisplayCopyDisplayMode(current)
    else { throw PilotError.unstable_window }
    id = current
    bounds = CGDisplayBounds(current)
    vendor = CGDisplayVendorNumber(current)
    model = CGDisplayModelNumber(current)
    serial = CGDisplaySerialNumber(current)
    rotation = CGDisplayRotation(current)
    pixelWidth = mode.pixelWidth
    pixelHeight = mode.pixelHeight
  }
}

// Only fixed system applications are addressable. AX objects stay on this host.
@MainActor struct MacDesktopFocus {
  static let apps = [
    "terminal": ("com.apple.Terminal", "/System/Applications/Utilities/Terminal.app"),
    "textedit": ("com.apple.TextEdit", "/System/Applications/TextEdit.app"),
    "calculator": ("com.apple.calculator", "/System/Applications/Calculator.app"),
    "finder": ("com.apple.finder", "/System/Library/CoreServices/Finder.app"),
    "safari": ("com.apple.Safari", "/Applications/Safari.app")
  ]
  let pid: pid_t
  static let browsers = ["com.google.Chrome","com.microsoft.edgemac","org.mozilla.firefox","com.apple.Safari"]
  let name: String
  var browser: Bool { name == "browser" || name == "safari" }
  let window: AXUIElement?
  let field: AXUIElement?
  let bounds: CGRect?

  init?() {
    guard let app = NSWorkspace.shared.frontmostApplication else { return nil }
    pid = app.processIdentifier
    let node = AXUIElementCreateApplication(pid)
    AXUIElementSetMessagingTimeout(node, 0.15)
    func element(_ key: String) -> AXUIElement? {
      guard let value = AXTarget.read(node, key), CFGetTypeID(value) == AXUIElementGetTypeID()
      else { return nil }
      return (value as! AXUIElement)
    }
    window = element("AXFocusedWindow")
    field = element("AXFocusedUIElement")
    bounds = window.flatMap { AXTarget.rect($0) }
    name = Self.apps.first { $0.value.0 == app.bundleIdentifier }?.key ?? (Self.browsers.contains(app.bundleIdentifier ?? "") ? "browser" : "other")
  }

  func matches(_ other: Self?) -> Bool {
    guard let other else { return false }
    return pid == other.pid && window == other.window && field == other.field && bounds == other.bounds
  }

  func rect(_ screen: CGRect, _ width: Int, _ height: Int) -> [Int]? {
    guard let bounds, screen.width > 0, screen.height > 0 else { return nil }
    let box = bounds.intersection(screen)
    guard !box.isEmpty else { return nil }
    let sx = CGFloat(width)/screen.width, sy = CGFloat(height)/screen.height
    let x = Int((box.minX-screen.minX)*sx), y = Int((box.minY-screen.minY)*sy)
    return [x,y,min(width,Int(ceil((box.maxX-screen.minX)*sx)))-x,
      min(height,Int(ceil((box.maxY-screen.minY)*sy)))-y]
  }

  static func perform(_ event: Object) -> String? {
    guard let key = event["app"] as? String, let (id,path) = apps[key]
    else { return "unsupported_input" }
    if event["kind"] as? String == "openApp" {
      guard Bundle(path:path)?.bundleIdentifier == id else { return "launch_failed" }
      NSWorkspace.shared.openApplication(at: URL(fileURLWithPath:path),
        configuration: NSWorkspace.OpenConfiguration(), completionHandler: nil)
      return nil
    }
    let running = NSRunningApplication.runningApplications(withBundleIdentifier:id)
    guard running.count == 1, let app = running.first else {
      return running.isEmpty ? "window_not_found" : "ambiguous_window"
    }
    let node = AXUIElementCreateApplication(app.processIdentifier)
    AXUIElementSetMessagingTimeout(node, 0.2)
    let windows = (AXTarget.read(node, "AXWindows") as? [AXUIElement] ?? []).filter {
      AXTarget.read($0, "AXMinimized") as? Bool == false &&
      AXTarget.read($0, "AXRole") as? String == "AXWindow"
    }
    guard windows.count == 1, let window = windows.first else {
      return windows.isEmpty ? "window_not_found" : "ambiguous_window"
    }
    guard AXTarget.activate(app, node: node) else { return "focus_denied" }
    AXUIElementPerformAction(window, "AXRaise" as CFString)
    return nil
  }
}
