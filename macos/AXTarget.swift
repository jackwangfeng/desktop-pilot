import AppKit
import ApplicationServices
import Foundation
import ScreenCaptureKit

/// A session is pinned to one WindowServer window and one accessibility object.
/// AX has no public CGWindowID lookup, so both sides must match uniquely.
@MainActor final class AXTarget: Target {
  private enum Failure: String, LocalizedError {
    case accessibility_denied, screen_recording_denied, window_changed
    case ambiguous_window, tree_limit, invalid_action, action_failed, invalid_text
    case stale_controls, capture_failed
    var errorDescription: String? { rawValue }
  }

  private struct Item {
    let node: AXUIElement
    let data: [String: Any]
  }
  private let pid: pid_t
  private let windowID: CGWindowID
  private let title: String
  private let app: AXUIElement
  private let root: AXUIElement
  private var items: [String: Item] = [:]

  init(pid: pid_t, windowID: CGWindowID, title: String) throws {
    guard AXIsProcessTrusted() else { throw Failure.accessibility_denied }
    guard CGPreflightScreenCaptureAccess() else { throw Failure.screen_recording_denied }
    self.pid = pid
    self.windowID = windowID
    self.title = title
    let app = AXUIElementCreateApplication(pid)
    self.app = app
    AXUIElementSetMessagingTimeout(app, 0.5)
    root = try Self.match(app, pid, windowID, title)
  }

  private static func read(_ node: AXUIElement, _ key: String) -> CFTypeRef? {
    var value: CFTypeRef?
    guard AXUIElementCopyAttributeValue(node, key as CFString, &value) == .success else {
      return nil
    }
    return value
  }

  private static func rect(_ node: AXUIElement) -> CGRect? {
    guard let p = read(node, "AXPosition"), CFGetTypeID(p) == AXValueGetTypeID(),
      let s = read(node, "AXSize"), CFGetTypeID(s) == AXValueGetTypeID()
    else { return nil }
    var origin = CGPoint.zero
    var size = CGSize.zero
    guard AXValueGetValue(p as! AXValue, .cgPoint, &origin),
      AXValueGetValue(s as! AXValue, .cgSize, &size),
      origin.x.isFinite, origin.y.isFinite, size.width > 0, size.height > 0,
      abs(origin.x) < 1_000_000, abs(origin.y) < 1_000_000,
      size.width < 1_000_000, size.height < 1_000_000
    else { return nil }
    return CGRect(origin: origin, size: size).integral
  }

  private static func numbers(_ box: CGRect) -> [Int] {
    [Int(box.minX), Int(box.minY), Int(box.width), Int(box.height)]
  }

  private static func match(_ app: AXUIElement, _ pid: pid_t, _ wid: CGWindowID, _ title: String)
    throws -> AXUIElement
  {
    guard
      let windows = CGWindowListCopyWindowInfo(.optionOnScreenOnly, kCGNullWindowID)
        as? [[String: Any]],
      let selected = windows.first(where: { $0["kCGWindowNumber"] as? UInt32 == wid }),
      selected["kCGWindowOwnerPID"] as? Int32 == pid,
      (selected["kCGWindowName"] as? String ?? "") == title,
      let bounds = selected["kCGWindowBounds"] as? NSDictionary,
      let box = CGRect(dictionaryRepresentation: bounds),
      box.width > 0, box.height > 0, box.width * box.height <= 16_777_216,
      let candidates = read(app, "AXWindows") as? [AXUIElement]
    else { throw Failure.window_changed }
    let same = windows.filter {
      $0["kCGWindowOwnerPID"] as? Int32 == pid && ($0["kCGWindowName"] as? String ?? "") == title
        && ($0["kCGWindowBounds"] as? NSDictionary) == bounds
    }
    let matches = candidates.filter {
      (read($0, "AXTitle") as? String ?? "") == title && rect($0) == box.integral
    }
    guard same.count == 1, matches.count == 1 else { throw Failure.ambiguous_window }
    return matches[0]
  }

  private func bounds() throws -> CGRect {
    let current = try Self.match(app, pid, windowID, title)
    guard CFEqual(current, root), let box = Self.rect(root) else { throw Failure.window_changed }
    return box
  }

  func grab() async throws -> CGImage {
    let box = try bounds()
    let content = try await SCShareableContent.excludingDesktopWindows(
      true, onScreenWindowsOnly: true)
    guard let w = content.windows.first(where: { $0.windowID == windowID }),
      w.owningApplication?.processID == pid, w.frame.integral == box,
      (w.title ?? "") == title
    else { throw Failure.window_changed }
    let filter = SCContentFilter(desktopIndependentWindow: w)
    let config = SCStreamConfiguration()
    config.width = Int(box.width)
    config.height = Int(box.height)
    config.showsCursor = false
    config.ignoreShadowsSingleWindow = true
    config.ignoreGlobalClipSingleWindow = true
    config.includeChildWindows = false
    let image = try await SCScreenshotManager.captureImage(
      contentFilter: filter, configuration: config)
    guard try bounds() == box, image.width == config.width, image.height == config.height else {
      throw Failure.capture_failed
    }
    return image
  }

  private func metadata(_ box: CGRect) -> Object {
    ["xid": Int(windowID), "pid": Int(pid), "title": title, "rect": Self.numbers(box)]
  }

  func info() throws -> Object {
    metadata(try bounds())
  }

  func focus() throws {
    _ = try bounds()
    guard let running = NSRunningApplication(processIdentifier: pid), !running.isTerminated,
      running.isActive || running.activate(options: [])
    else { throw Failure.action_failed }
    _ = try bounds()
    guard AXUIElementPerformAction(root, "AXRaise" as CFString) == .success else {
      throw Failure.action_failed
    }
    // Activation can finish after AXRaise returns. Never report another
    // window belonging to the same application as the requested target.
    for attempt in 0...5 {
      if attempt > 0 { Thread.sleep(forTimeInterval: 0.01) }
      if running.isActive, let focused = Self.read(app, "AXFocusedWindow"),
        CFEqual(focused, root)
      {
        _ = try bounds()
        return
      }
    }
    throw Failure.action_failed
  }

  private static func isPublic(_ node: AXUIElement, _ kind: String) -> Bool {
    if kind == "AXSecureTextField" { return false }
    for key in ["AXSubrole", "AXProtectedContent", "AXHidden"] {
      var value: CFTypeRef?
      switch AXUIElementCopyAttributeValue(node, key as CFString, &value) {
      case .attributeUnsupported, .noValue: continue
      case .success:
        if key == "AXSubrole" {
          guard let role = value as? String, role != "AXSecureTextField" else { return false }
        } else if value as? Bool != false {
          return false
        }
      default: return false
      }
    }
    return true
  }

  // Do not materialize an unbounded AXChildren array before checking the budget.
  private static func children(_ node: AXUIElement, budget: Int) throws -> [AXUIElement] {
    let key = "AXChildren" as CFString
    var count: CFIndex = 0
    switch AXUIElementGetAttributeValueCount(node, key, &count) {
    case .attributeUnsupported, .noValue: return []
    case .success: break
    default: throw Failure.stale_controls
    }
    guard count > 0 else { return [] }
    guard count <= budget else { throw Failure.tree_limit }
    var value: CFArray?
    guard AXUIElementCopyAttributeValues(node, key, 0, count, &value) == .success,
      let result = value as? [AXUIElement], result.count == count
    else { throw Failure.stale_controls }
    return result
  }

  func snapshot() throws -> Object {
    let box = try bounds()
    var next: [String: Item] = [:]
    var rows: [Object] = []
    var pending: [(AXUIElement, String?, Int, Int)] = [(root, nil, 0, 0)]
    var visited = 0
    var seen: [CFHashCode: [AXUIElement]] = [:]
    let old = Dictionary(grouping: items, by: { CFHash($0.value.node) })
    while let (node, parent, index, depth) = pending.popLast() {
      visited += 1
      guard visited <= 512, depth <= 24 else { throw Failure.tree_limit }
      var owner: pid_t = 0
      guard AXUIElementGetPid(node, &owner) == .success, owner == pid,
        let kind = Self.read(node, "AXRole") as? String, Self.isPublic(node, kind)
      else { continue }
      if parent != nil {
        if let window = Self.read(node, "AXWindow"), !CFEqual(window, root) { continue }
        if kind == "AXWindow" { continue }
      }
      let hash = CFHash(node)
      if seen[hash]?.contains(where: { CFEqual($0, node) }) == true { continue }
      seen[hash, default: []].append(node)
      let id = old[hash]?.first(where: { CFEqual($0.value.node, node) })?.key ?? UUID().uuidString
      let role: String
      switch kind {
      case "AXWindow": role = "window"
      case "AXGroup": role = "group"
      case "AXStaticText": role = "label"
      case "AXTextField": role = "text"
      case "AXTextArea": role = "text-area"
      case "AXButton": role = "push-button"
      case "AXCheckBox": role = "check-box"
      case "AXRadioButton": role = "radio-button"
      case "AXLink": role = "link"
      default: role = String(kind.prefix(128))
      }
      let children = try Self.children(node, budget: 512 - visited - pending.count)
      for (childIndex, child) in children.enumerated().reversed() {
        pending.append((child, id, childIndex, depth + 1))
      }
      let frame = parent == nil ? box : Self.rect(node)
      let enabled = Self.read(node, "AXEnabled") as? Bool == true
      var actions: [String] = []
      if enabled, let frame, box.contains(frame),
        let window = Self.read(node, "AXWindow"), CFEqual(window, root)
      {
        switch kind {
        case "AXTextField", "AXTextArea":
          var writable = DarwinBoolean(false)
          if AXUIElementIsAttributeSettable(node, "AXValue" as CFString, &writable) == .success
            && writable.boolValue
          {
            actions = ["set_text"]
          }
        case "AXButton", "AXCheckBox", "AXRadioButton", "AXLink":
          var names: CFArray?
          if AXUIElementCopyActionNames(node, &names) == .success
            && (names as? [String])?.contains("AXPress") == true
          {
            actions = ["invoke"]
          }
        default: break
        }
      }
      let keys = kind == "AXStaticText"
        ? ["AXValue", "AXTitle", "AXDescription"]
        : ["AXTitle", "AXDescription", "AXPlaceholderValue"]
      let name = keys.lazy.compactMap { Self.read(node, $0) as? String }.first { !$0.isEmpty } ?? ""
      let checked =
        (role == "radio-button" || role == "check-box")
        && Self.read(node, "AXValue") as? Bool == true
      let row: Object = [
        "id": id, "name": String(name.unicodeScalars.prefix(256)),
        "rect": frame.map(Self.numbers) ?? [0, 0, 0, 0],
        "role": role, "actions": actions, "enabled": enabled,
        "focused": Self.read(node, "AXFocused") as? Bool == true, "checked": checked,
        "ax_role": String(kind.prefix(128)), "container": !children.isEmpty,
        "parent": parent as Any? ?? NSNull(), "index": index, "depth": depth,
      ]
      next[id] = Item(node: node, data: row)
      rows.append(row)
    }
    guard try bounds() == box else { throw Failure.window_changed }
    items = next
    return ["window": metadata(box), "controls": rows]
  }

  func remoteInput(_ event: Object) throws {
    guard let kind = event["kind"] as? String else { throw Failure.invalid_action }
    let box = try bounds()
    func integer(_ key: String) throws -> Int {
      guard let n = event[key] as? NSNumber, CFGetTypeID(n) != CFBooleanGetTypeID(),
        let value = Int(n.stringValue) else { throw Failure.invalid_action }
      return value
    }
    func front() -> Bool {
      guard NSWorkspace.shared.frontmostApplication?.processIdentifier == pid,
        let focused = Self.read(app, "AXFocusedWindow") else { return false }
      return CFEqual(focused, root)
    }
    func verify(_ point: CGPoint? = nil) throws {
      guard try bounds() == box, front() else { throw Failure.window_changed }
      guard let point else { return }
      // Process-targeted events may otherwise reach a window beneath a popup.
      guard let windows = CGWindowListCopyWindowInfo(.optionOnScreenOnly, kCGNullWindowID)
        as? [Object], let hit = windows.first(where: { row in
          guard let r = row["kCGWindowBounds"] as? NSDictionary,
            let area = CGRect(dictionaryRepresentation: r) else { return false }
          return (row["kCGWindowAlpha"] as? Double ?? 1) > 0 && area.contains(point)
        }), hit["kCGWindowNumber"] as? UInt32 == windowID else { throw Failure.window_changed }
      var node: AXUIElement?
      guard AXUIElementCopyElementAtPosition(AXUIElementCreateSystemWide(), Float(point.x),
        Float(point.y), &node) == .success, let node,
        CFEqual(node, root) || Self.read(node, "AXWindow").map({ CFEqual($0, root) }) == true,
        let role = Self.read(node, "AXRole") as? String, Self.isPublic(node, role)
      else { throw Failure.window_changed }
    }
    func post(_ event: CGEvent) {
      event.flags = []
      event.postToPid(pid)
    }
    switch kind {
    case "click", "scroll":
      let x = try integer("x")
      let y = try integer("y")
      guard (0..<Int(box.width)).contains(x), (0..<Int(box.height)).contains(y) else {
        throw Failure.invalid_action
      }
      let point = CGPoint(x: box.minX + CGFloat(x) + 0.5, y: box.minY + CGFloat(y) + 0.5)
      if kind == "scroll" {
        let dy = try integer("dy")
        guard (-600...600).contains(dy), dy != 0,
          let wheel = CGEvent(scrollWheelEvent2Source: nil, units: .pixel, wheelCount: 1,
            wheel1: Int32(-dy), wheel2: 0, wheel3: 0) else { throw Failure.invalid_action }
        wheel.location = point
        try verify(point)
        post(wheel)
        return
      }
      let count = try integer("count")
      guard (1...2).contains(count), let button = event["button"] as? String,
        button == "left" || button == "right" else { throw Failure.invalid_action }
      let left = button == "left"
      let mouse: CGMouseButton = left ? .left : .right
      if !front() { try focus() }
      for click in 1...count {
        try verify(point)
        guard let down = CGEvent(mouseEventSource: nil, mouseType: left ? .leftMouseDown : .rightMouseDown,
          mouseCursorPosition: point, mouseButton: mouse),
          let up = CGEvent(mouseEventSource: nil, mouseType: left ? .leftMouseUp : .rightMouseUp,
            mouseCursorPosition: point, mouseButton: mouse) else { throw Failure.action_failed }
        down.setIntegerValueField(.mouseEventClickState, value: Int64(click))
        up.setIntegerValueField(.mouseEventClickState, value: Int64(click))
        post(down)
        post(up)
      }
    case "key", "text":
      let keys: [String: CGKeyCode] = [
        "enter": 36, "backspace": 51, "delete": 117, "tab": 48, "left": 123,
        "right": 124, "up": 126, "down": 125, "escape": 53,
      ]
      let code: CGKeyCode
      var unicode: [UniChar] = []
      if kind == "text" {
        guard let text = event["text"] as? String, (1...32).contains(text.utf8.count),
          text.rangeOfCharacter(from: .controlCharacters.union(.newlines)) == nil
        else { throw Failure.invalid_text }
        code = 0
        unicode = Array(text.utf16)
      } else {
        guard let name = event["key"] as? String, let key = keys[name] else {
          throw Failure.invalid_action
        }
        code = key
      }
      guard let down = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: true),
        let up = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: false)
      else { throw Failure.action_failed }
      if !unicode.isEmpty {
        down.keyboardSetUnicodeString(stringLength: unicode.count, unicodeString: unicode)
        up.keyboardSetUnicodeString(stringLength: unicode.count, unicodeString: unicode)
      }
      try verify()
      guard let object = Self.read(app, "AXFocusedUIElement"),
        CFGetTypeID(object) == AXUIElementGetTypeID() else { throw Failure.window_changed }
      let field = object as! AXUIElement
      guard CFEqual(field, root) || Self.read(field, "AXWindow").map({ CFEqual($0, root) }) == true,
        let role = Self.read(field, "AXRole") as? String, Self.isPublic(field, role), front()
      else { throw Failure.window_changed }
      post(down)
      post(up)
    default: throw Failure.invalid_action
    }
  }

  func act(_ id: String, op: String, value: String?) throws {
    guard let previous = items[id] else { throw Failure.stale_controls }
    _ = try snapshot()
    guard let current = items[id], CFEqual(current.node, previous.node),
      NSDictionary(dictionary: previous.data).isEqual(to: current.data)
    else { throw Failure.stale_controls }
    guard (current.data["actions"] as? [String])?.contains(op) == true else {
      throw Failure.invalid_action
    }
    let status: AXError
    switch op {
    case "invoke" where value == nil:
      status = AXUIElementPerformAction(current.node, "AXPress" as CFString)
    case "set_text":
      guard let value, !value.isEmpty, value.count <= 256,
        value.rangeOfCharacter(from: .controlCharacters) == nil
      else { throw Failure.invalid_text }
      status = AXUIElementSetAttributeValue(current.node, "AXValue" as CFString, value as CFString)
    default: throw Failure.invalid_action
    }
    guard status == .success else { throw Failure.action_failed }
  }
}
