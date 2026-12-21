import AppKit
import ApplicationServices
import ScreenCaptureKit
import Carbon.HIToolbox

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

    // A headless Mac Studio exposes "unkn"/"virt" through Core Graphics.
    // Never route a removed secondary monitor to an unrelated primary.
    private var headless: Bool { vendor == 0x756e6b6e && model == 0x76697274 && serial == 0 }

    func replacement(in screens: [Display], singleAtStart: Bool) -> Display? {
      if let same = screens.first(where: {
        $0.id == id && $0.vendor == vendor && $0.model == model && $0.serial == serial
      }) { return same }
      if serial != 0 {
        let matches = screens.filter { $0.vendor == vendor && $0.model == model && $0.serial == serial }
        if matches.count == 1 { return matches[0] }
      }
      guard singleAtStart, primary, screens.count == 1, let only = screens.first,
        only.primary, only.headless || headless else { return nil }
      return only
    }
  }

  private let display: Display
  private var width = 0
  private var height = 0
  private let showCursor: Bool
  private var cachedFilter: SCContentFilter?
  private let drag = DragState()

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

  static func resolution(_ source: CGSize, hd: Bool) -> (Int,Int) {
    let scale = min(1, (hd ? 2560 : 1600) / source.width, (hd ? 1600 : 1200) / source.height)
    return (max(2, Int((source.width * scale).rounded())),
            max(2, Int((source.height * scale).rounded())))
  }

  func setHD(_ enabled: Bool) {
    let source = enabled ? CGSize(width: display.pixelWidth, height: display.pixelHeight)
                         : display.bounds.size
    (width, height) = Self.resolution(source, hd: enabled)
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
    let image: CGImage
    do {
      image = try await SCScreenshotManager.captureImage(contentFilter: filter, configuration: config)
    } catch {
      cachedFilter = nil
      throw error
    }
    try verify()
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
        "f": 3, "w": 13, "t": 17, "l": 37, "space": 49,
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
