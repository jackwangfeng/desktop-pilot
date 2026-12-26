import AppKit
import ApplicationServices
import Foundation
import ScreenCaptureKit

/// A session is pinned to one WindowServer window and one accessibility object.
/// AX has no public CGWindowID lookup, so both sides must match uniquely.
@MainActor final class AXTarget: Target {
  enum Failure: String, LocalizedError {
    case accessibility_denied, screen_recording_denied, window_changed
    case ambiguous_window, tree_limit, invalid_action, action_failed, invalid_text
    case stale_controls, capture_failed, outcome_unknown, unsupported_browser
    var errorDescription: String? { rawValue }
  }

  private struct Item {
    let node: AXUIElement
    let data: [String: Any]
  }
  private let pid: pid_t
  var nativeOnly = false
  var bundleID: String? { NSRunningApplication(processIdentifier: pid)?.bundleIdentifier }
  let processStarted: Int64?
  private let windowID: CGWindowID
  private let title: String
  private let app: AXUIElement
  private var pinnedSubtitle: String?
  private let root: AXUIElement
  private var items: [String: Item] = [:]

  // Short-lived: one WindowServer query per bind, after permission.
  // AX handshakes can proceed while WindowServer enumerates the windows.
  private final class WindowLookup: @unchecked Sendable {
    private let done = DispatchSemaphore(value: 0)
    private var result: CFArray?
    private var allowed = false

    init(_ probe: LiveSession.Preflight?) {
      DispatchQueue.global(qos: .userInitiated).async { [self] in
        allowed = probe?.result() ?? CGPreflightScreenCaptureAccess()
        if allowed {
          result = CGWindowListCopyWindowInfo([.optionOnScreenOnly,.excludeDesktopElements], kCGNullWindowID)
        }
        done.signal()
      }
    }

    func take() throws -> CFArray {
      done.wait()
      guard allowed else { throw Failure.screen_recording_denied }
      guard let result else { throw Failure.window_changed }
      return result
    }
  }

  init(pid: pid_t, windowID: CGWindowID, title: String, requireDesktopWindow: Bool = false, screenProbe: LiveSession.Preflight? = nil) throws {
    guard AXIsProcessTrusted() else { throw Failure.accessibility_denied }
    let lookup = requireDesktopWindow ? WindowLookup(screenProbe) : nil
    let screen = requireDesktopWindow ? nil : LiveSession.Preflight { CGPreflightScreenCaptureAccess() }
    self.pid = pid
    processStarted = NSRunningApplication(processIdentifier: pid)?.launchDate.map {
      Int64($0.timeIntervalSince1970 * 1_000_000)
    } ?? Self.processBirth(pid)
    self.windowID = windowID
    self.title = title
    let app = AXUIElementCreateApplication(pid)
    self.app = app
    AXUIElementSetMessagingTimeout(app, 0.5)
    // Overlap the first AX handshake with permission discovery. Only request
    // opaque window references here. Match titles and geometry after consent.
    let windows = Self.read(app, "AXWindows") as? [AXUIElement]
    if let screen, !screen.result() { throw Failure.screen_recording_denied }
    let listing = try lookup?.take()
    // Some single-window utilities expose a view subtitle only through AX.
    // Pin it exactly, only for explicit toolbar lookups on non-documents.
    var subtitle: String?
    if requireDesktopWindow, let scope = ProcessInfo.processInfo.environment["PILOT_AX_TOOLBAR_BUNDLE"],
      !scope.isEmpty, NSRunningApplication(processIdentifier:pid)?.bundleIdentifier == scope,
      let windows, windows.count == 1, let only = windows.first,
      let label = Self.read(only,"AXTitle") as? String, !title.isEmpty, label.hasPrefix(title + " – ") {
      var doc: CFTypeRef?
      let status = AXUIElementCopyAttributeValue(only,"AXDocument" as CFString,&doc)
      if status == .attributeUnsupported || status == .noValue { subtitle = label }
    }
    pinnedSubtitle = subtitle
    root = try Self.match(app, pid, windowID, title, desktop: requireDesktopWindow, initial: windows,
                          listing: listing, subtitle:subtitle)
  }

  // LaunchServices sometimes omits the launch date for long-lived agents.
  // Require a verified creation time even then. Never identify by PID alone.
  private static func processBirth(_ pid: pid_t) -> Int64? {
    var info = proc_bsdinfo()
    let size = Int32(MemoryLayout<proc_bsdinfo>.size)
    guard proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, &info, size) == size,
      info.pbi_pid == pid, info.pbi_start_tvsec > 0 else { return nil }
    return Int64(info.pbi_start_tvsec) * 1_000_000 + Int64(info.pbi_start_tvusec)
  }

  func ownsFocus(_ focus: MacDesktopFocus) -> Bool {
    guard let window = focus.window else { return false }
    return pid == focus.pid && CFEqual(root,window)
  }

  func sameWindow(as other: AXTarget) -> Bool {
    pid == other.pid && windowID == other.windowID && title == other.title &&
      (processStarted == nil || processStarted == other.processStarted) && CFEqual(root, other.root)
  }

  static func read(_ node: AXUIElement, _ key: String) -> CFTypeRef? {
    var value: CFTypeRef?
    guard AXUIElementCopyAttributeValue(node, key as CFString, &value) == .success else {
      return nil
    }
    return value
  }

  static func rect(_ node: AXUIElement) -> CGRect? {
    var pair: CFArray?
    if AXUIElementCopyMultipleAttributeValues(node, ["AXPosition","AXSize"] as CFArray, [], &pair) == .success,
      let values = pair as? [AnyObject], values.count == 2,
      let frame = rect(values[0], values[1]) { return frame }
    return rect(read(node, "AXPosition"), read(node, "AXSize"))
  }

  private static func rect(_ position: CFTypeRef?, _ dimensions: CFTypeRef?) -> CGRect? {
    guard let p = position, CFGetTypeID(p) == AXValueGetTypeID(),
      let s = dimensions, CFGetTypeID(s) == AXValueGetTypeID()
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

  private static func match(_ app: AXUIElement, _ pid: pid_t, _ wid: CGWindowID, _ title: String, desktop: Bool = false, initial: [AXUIElement]? = nil, listing: CFArray? = nil, subtitle: String? = nil)
    throws -> AXUIElement
  {
    guard
      let windows = (listing ?? CGWindowListCopyWindowInfo(desktop ? [.optionOnScreenOnly, .excludeDesktopElements] : .optionOnScreenOnly, kCGNullWindowID))
        as? [[String: Any]],
      let selected = windows.first(where: { $0["kCGWindowNumber"] as? UInt32 == wid }),
      selected["kCGWindowOwnerPID"] as? Int32 == pid,
      !desktop || (pid > 0 && pid != getpid() && wid > 0 && selected["kCGWindowLayer"] as? Int == 0),
      (selected["kCGWindowName"] as? String ?? "") == title,
      let bounds = selected["kCGWindowBounds"] as? NSDictionary,
      let box = CGRect(dictionaryRepresentation: bounds),
      box.width > 0, box.height > 0, box.width * box.height <= 16_777_216,
      let candidates = initial ?? (read(app, "AXWindows") as? [AXUIElement])
    else { throw Failure.window_changed }
    let same = windows.filter {
      $0["kCGWindowOwnerPID"] as? Int32 == pid && ($0["kCGWindowName"] as? String ?? "") == title
        && ($0["kCGWindowBounds"] as? NSDictionary) == bounds
    }
    let chrome = NSRunningApplication(processIdentifier: pid)?.bundleIdentifier == "com.google.Chrome"
      && !title.isEmpty
    let matches = candidates.filter {
      let label = read($0, "AXTitle") as? String ?? ""
      if let subtitle {
        return candidates.count == 1 && label == subtitle && rect($0) == box.integral
      }
      let decorated = chrome && (label == title + " - Google Chrome"
        || label.hasPrefix(title + " - Google Chrome - "))
      // Document windows can append a localized page counter to AXTitle.
      // Only accept the suffix with an independent exact document basename.
      let documentTitle = !title.isEmpty && label.hasPrefix(title + " – ")
        && (read($0,"AXDocument") as? String).flatMap { URL(string:$0) }
          .map { $0.isFileURL && $0.lastPathComponent == title } == true
      return (label == title || decorated || documentTitle) && rect($0) == box.integral
    }
    guard same.count == 1, matches.count == 1 else { throw Failure.ambiguous_window }
    return matches[0]
  }

  private func bounds() throws -> CGRect {
    let current = try Self.match(app, pid, windowID, title, subtitle:pinnedSubtitle)
    guard CFEqual(current, root), let box = Self.rect(root) else { throw Failure.window_changed }
    return box
  }

  private var editorSettlesAt: ContinuousClock.Instant?

  func grab() async throws -> CGImage {
    if let deadline = editorSettlesAt {
      editorSettlesAt = nil
      try await Task.sleep(until: deadline, clock: .continuous)
    }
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

  // A background sharing agent cannot always activate another application
  // directly. Use the same authorized accessibility session as AXRaise.
  static func activate(_ running: NSRunningApplication, node: AXUIElement) -> Bool {
    guard !running.isTerminated else { return false }
    return running.isActive ||
      AXUIElementSetAttributeValue(node, "AXFrontmost" as CFString, kCFBooleanTrue) == .success ||
      running.activate(options: [])
  }

  func focus() throws {
    _ = try bounds()
    guard let running = NSRunningApplication(processIdentifier: pid), !running.isTerminated,
      Self.activate(running, node: app)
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

  private static func publicIdentity(_ node: AXUIElement) -> (String, CFTypeRef?)? {
    let keys = ["AXRole","AXSubrole","AXProtectedContent","AXHidden","AXWindow"]
    var raw: CFArray?
    if AXUIElementCopyMultipleAttributeValues(node, keys as CFArray, [], &raw) == .success,
      let values = raw as? [AnyObject], values.count == keys.count {
      guard let kind = values[0] as? String, kind != "AXSecureTextField",
        publicAttributes(values[1...3]) else { return nil }
      // Missing owners may only contribute passive rows, never actions.
      let owner = values[4]
      if CFGetTypeID(owner) == AXValueGetTypeID() {
        var error = AXError.failure
        guard AXValueGetValue(owner as! AXValue, .axError, &error),
          error == .noValue || error == .attributeUnsupported else { return nil }
        return (kind, nil)
      }
      return (kind, owner)
    }
    guard let kind = read(node,"AXRole") as? String, isPublic(node,kind) else {return nil}
    return (kind, read(node,"AXWindow"))
  }

  private static func publicAttributes(_ values: ArraySlice<AnyObject>) -> Bool {
    for (index, value) in values.enumerated() {
      if CFGetTypeID(value) == AXValueGetTypeID() {
        var error = AXError.failure
        guard AXValueGetValue(value as! AXValue, .axError, &error),
          error == .attributeUnsupported || error == .noValue else { return false }
      } else if index == 0 {
        guard let role = value as? String, role != "AXSecureTextField" else { return false }
      } else if value as? Bool != false { return false }
    }
    return true
  }

  private static func isPublic(_ node: AXUIElement, _ kind: String) -> Bool {
    if kind == "AXSecureTextField" { return false }
    let keys = ["AXSubrole", "AXProtectedContent", "AXHidden"]
    var raw: CFArray?
    if AXUIElementCopyMultipleAttributeValues(node, keys as CFArray, [], &raw) == .success,
      let values = raw as? [AnyObject], values.count == keys.count {
      return publicAttributes(values[...])
    }
    for key in keys {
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

  // Read metadata in one IPC after checking protected content. Never ask
  // for a text editor's value or fetch unbounded children in this batch.
  private static func metadataFields(_ node: AXUIElement, includeValue: Bool = false) -> [String: CFTypeRef] {
    var keys = ["AXPosition", "AXSize", "AXTitle", "AXDescription",
                "AXPlaceholderValue", "AXEnabled", "AXFocused"]
    if includeValue { keys.append("AXValue") }
    var raw: CFArray?
    if AXUIElementCopyMultipleAttributeValues(node, keys as CFArray, [], &raw) == .success,
       let values = raw as? [AnyObject], values.count == keys.count {
      return Dictionary(uniqueKeysWithValues: zip(keys, values))
    }
    return Dictionary(uniqueKeysWithValues: keys.compactMap { key in
      read(node, key).map { (key, $0) }
    })
  }

  // NSTextView may omit AXEnabled. Never override false or a transient error.
  private func enabled(_ node: AXUIElement, _ kind: String, _ fields: [String:CFTypeRef]) -> Bool {
    if let value = fields["AXEnabled"] as? Bool { return value }
    guard nativeOnly, kind == "AXTextArea" else { return false }
    var explicit: CFTypeRef?
    var writable = DarwinBoolean(false)
    return AXUIElementCopyAttributeValue(node, "AXEnabled" as CFString, &explicit) == .attributeUnsupported
      && AXUIElementIsAttributeSettable(node, "AXValue" as CFString, &writable) == .success
      && writable.boolValue
  }

  private func editorID(_ node: AXUIElement, _ kind: String) -> String? {
    guard nativeOnly, kind == "AXTextArea" else { return nil }
    return Self.read(node, "AXIdentifier") as? String
  }

  func snapshot() throws -> Object { try snapshot(document: nil) }

  enum Observation {
    case transition(Object)
    case pair(Object, Object)
  }

  // An explicit receipt can advance a static keypad without a second full
  // traversal. Always walk the entire current tree, including duplicate names.
  // Anything beyond one changed label goes through normal stabilization.
  func observations(toolbarOnly: Bool, named: String?, receipt: String? = nil,
                    prior: Object? = nil) throws -> Observation {
    let box = try bounds()
    let first = try snapshot(document:nil, pinned:box, toolbarOnly:toolbarOnly, named:named)
    guard Self.rect(root) == box else { throw Failure.window_changed }
    if nativeOnly, !toolbarOnly, let prior, let receipt, let named,
      let id = stableButton(prior:prior, current:first, receipt:receipt, name:named),
      let button = items[id] {
      try validateReference(button)
      guard try bounds() == box else { throw Failure.window_changed }
      return .transition(first)
    }
    let next = try snapshot(document:nil, pinned:box, toolbarOnly:toolbarOnly, named:named)
    guard try bounds() == box else { throw Failure.window_changed }
    return .pair(first,next)
  }

  private func stableButton(prior: Object, current: Object, receipt: String, name: String) -> String? {
    guard let oldWindow = prior["window"] as? Object, let window = current["window"] as? Object,
      NSDictionary(dictionary:oldWindow).isEqual(to:window),
      let old = prior["controls"] as? [Object], let rows = current["controls"] as? [Object],
      old.count == rows.count else { return nil }
    var button: String?
    var changed = false
    for (before,row) in zip(old,rows) {
      var a = before, b = row
      // The action list is projected onto this request's name. Check the
      // target's current capability and reference instead of reusing it.
      a.removeValue(forKey:"actions")
      b.removeValue(forKey:"actions")
      if row["role"] as? String == "label", row["name"] as? String == receipt {
        guard !changed, before["name"] as? String != receipt else { return nil }
        changed = true
        for key in ["name","rect"] {
          a.removeValue(forKey:key)
          b.removeValue(forKey:key)
        }
      }
      guard NSDictionary(dictionary:a).isEqual(to:b) else { return nil }
      if row["name"] as? String == name {
        guard button == nil, row["role"] as? String == "push-button",
          row["actions"] as? [String] == ["invoke"], let id = row["id"] as? String else { return nil }
        button = id
      }
    }
    return changed ? button : nil
  }

  func namedSnapshot(_ name: String?, toolbarOnly: Bool) throws -> Object {
    try snapshot(document:nil, toolbarOnly:toolbarOnly, named:name)
  }

  // An associated static label is useful for editors without a title or
  // placeholder. Never follow an association to an editor or another window.
  private func webLabel(_ node: AXUIElement) -> String? {
    guard let raw = Self.read(node,"AXTitleUIElement"), CFGetTypeID(raw) == AXUIElementGetTypeID()
      else { return nil }
    let label = raw as! AXUIElement
    var owner: pid_t = 0
    guard AXUIElementGetPid(label, &owner) == .success, owner == pid,
      let (role,window) = Self.publicIdentity(label), role == "AXStaticText",
      let window, CFEqual(window,root) else { return nil }
    return Self.read(label,"AXTitle") as? String ?? Self.read(label,"AXValue") as? String
  }

  private func hit(_ node: AXUIElement, in frame: CGRect) -> Bool {
    var hit: AXUIElement?
    guard AXUIElementCopyElementAtPosition(AXUIElementCreateSystemWide(), Float(frame.midX),
      Float(frame.midY), &hit) == .success else { return false }
    for _ in 0..<64 {
      guard let current = hit, Self.publicIdentity(current) != nil else { return false }
      if CFEqual(node,current) { return true }
      guard let parent = Self.read(current,"AXParent"), CFGetTypeID(parent) == AXUIElementGetTypeID()
        else { return false }
      hit = (parent as! AXUIElement)
    }
    return false
  }

  private func snapshot(document: AXUIElement?, guidedWeb: Bool = false, pinned: CGRect? = nil, toolbarOnly: Bool = false, named: String? = nil) throws -> Object {
    if pinnedSubtitle != nil && !toolbarOnly { throw Failure.invalid_action }
    let box = try pinned ?? bounds()
    observedChildren = nil
    var next: [String: Item] = [:]
    var rows: [Object] = []
    var hasAction = false
    var pending: [(AXUIElement, String?, Int, Int)] = [(document ?? root, nil, 0, 0)]
    let viewport = guidedWeb ? document.flatMap { Self.rect($0) }?.intersection(box) : nil
    let deadline = ContinuousClock.now.advanced(by:.milliseconds(1800))
    let limit = document == nil ? 512 : 4096
    var visited = 0
    var seen: [CFHashCode: [AXUIElement]] = [:]
    let old = Dictionary(grouping: items, by: { CFHash($0.value.node) })
    while let (node, parent, index, depth) = pending.popLast() {
      visited += 1
      guard !guidedWeb || ContinuousClock.now < deadline, visited <= limit, depth <= (document == nil ? 24 : 64) else { throw Failure.tree_limit }
      var owner: pid_t = 0
      guard AXUIElementGetPid(node, &owner) == .success, owner == pid,
        let (kind,ownerWindow) = Self.publicIdentity(node)
      else { continue }
      if nativeOnly && kind == "AXWebArea" { throw Failure.unsupported_browser }
      if parent != nil {
        if let window = ownerWindow, !CFEqual(window, root) { continue }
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
      case "AXPopUpButton" where guidedWeb, "AXComboBox" where guidedWeb: role = "combo-box"
      case "AXMenuItem" where guidedWeb: role = "menu-item"
      case "AXTab" where guidedWeb: role = "tab-item"
      default: role = String(kind.prefix(128))
      }
      // Descendants of a web editor may contain its value as AXStaticText.
      let skip = document != nil && (kind == "AXTextField" || kind == "AXTextArea" || kind == "AXComboBox" || (kind == "AXWebArea" && depth > 0))
      var children = skip ? [] : try Self.children(node, budget: limit - visited - pending.count)
      // Explicit toolbar namespace. Never fall back to a matching name in
      // the document, sidebar, or another toolbar. Re-resolve on each walk.
      if toolbarOnly && parent == nil {
        guard nativeOnly, document == nil else { throw Failure.invalid_action }
        children = try children.filter { child in
          var childPID: pid_t = 0
          guard AXUIElementGetPid(child, &childPID) == .success, childPID == pid,
            let role = Self.read(child,"AXRole") as? String else { throw Failure.stale_controls }
          if role == "AXWebArea" { throw Failure.unsupported_browser }
          return role == "AXToolbar"
        }
        guard children.count == 1, let (_,owner) = Self.publicIdentity(children[0]),
          let owner, CFEqual(owner,root) else { throw Failure.stale_controls }
      }
      if parent == nil && document == nil { observedChildren = children.count }
      for (childIndex, child) in children.enumerated().reversed() {
        pending.append((child, id, childIndex, depth + 1))
      }
      if guidedWeb && !["AXTextField","AXTextArea","AXButton","AXCheckBox","AXRadioButton",
          "AXLink","AXComboBox","AXPopUpButton","AXMenuItem","AXTab"].contains(kind) { continue }
      let fields = Self.metadataFields(node, includeValue: kind == "AXStaticText" || role == "radio-button" || role == "check-box")
      let frame = parent == nil && document == nil ? box : Self.rect(fields["AXPosition"], fields["AXSize"])
      let enabled = self.enabled(node,kind,fields)
      let keys = kind == "AXStaticText"
        ? ["AXValue", "AXTitle", "AXDescription"]
        : ["AXTitle", "AXDescription", "AXPlaceholderValue"]
      var name = keys.lazy.compactMap { key in
        fields[key] as? String
      }.first { !$0.isEmpty } ?? editorID(node,kind) ?? ""
      if guidedWeb {
        if (role == "text" || role == "text-area") && name.trimmingCharacters(in:.whitespacesAndNewlines).isEmpty {
          name = webLabel(node) ?? ""
        }
        guard !name.trimmingCharacters(in:.whitespacesAndNewlines).isEmpty,
          let frame, frame.width > 0, frame.height > 0, viewport?.contains(frame) == true,
          let window = ownerWindow, CFEqual(window,root), hit(node,in:frame) else { continue }
        guard rows.count < 256, ContinuousClock.now < deadline else { throw Failure.tree_limit }
      }
      var actions: [String] = []
      // A synchronous name query still observes every row twice, including
      // all duplicate labels. Keep one readiness witness as well.
      if (!hasAction || named == nil || name == named), enabled, let frame, box.contains(frame),
        let window = ownerWindow, CFEqual(window, root)
      {
        switch kind {
        case "AXTextField", "AXTextArea":
          var writable = DarwinBoolean(false)
          if AXUIElementIsAttributeSettable(node, "AXValue" as CFString, &writable) == .success
            && writable.boolValue
          {
            actions = document == nil || guidedWeb ? ["set_text"] : ["set_text","insert_text","replace_text","replace_input"]
          }
        case "AXButton", "AXCheckBox", "AXRadioButton", "AXLink",
          "AXPopUpButton" where guidedWeb, "AXComboBox" where guidedWeb,
          "AXMenuItem" where guidedWeb, "AXTab" where guidedWeb:
          var names: CFArray?
          if AXUIElementCopyActionNames(node, &names) == .success
            && (names as? [String])?.contains("AXPress") == true
          {
            actions = ["invoke"]
          }
        default: break
        }
      }
      if !actions.isEmpty { hasAction = true }
      let checked =
        (role == "radio-button" || role == "check-box")
        && fields["AXValue"] as? Bool == true
      let row: Object = [
        "id": id, "name": String(name.unicodeScalars.prefix(256)),
        "rect": frame.map(Self.numbers) ?? [0, 0, 0, 0],
        "role": role, "actions": actions, "enabled": enabled,
        "focused": fields["AXFocused"] as? Bool == true, "checked": checked,
        "ax_role": String(kind.prefix(128)), "container": !children.isEmpty,
        "parent": (guidedWeb ? nil : parent) as Any? ?? NSNull(), "index": index, "depth": depth,
      ]
      next[id] = Item(node: node, data: row)
      rows.append(row)
    }
    if pinned == nil { guard try bounds() == box else { throw Failure.window_changed } }
    items = next
    return ["window": metadata(box), "controls": rows]
  }

  func prepareButtonKeys(bundle: String) -> Bool {
    guard !bundle.isEmpty,
      NSRunningApplication(processIdentifier: pid)?.bundleIdentifier == bundle,
      CGPreflightPostEventAccess() else { return false }
    // Prime Quartz without posting any input.
    return CGEvent(keyboardEventSource: nil, virtualKey: 49, keyDown: true) != nil
  }

  // A child-count change is only a wake-up hint, never a control lease.
  // The next full observation must still authorize the requested button.
  private var observedChildren: Int?
  func waitForLayoutChange() {
    guard let count = observedChildren else { return }
    let deadline = ContinuousClock.now.advanced(by: .milliseconds(120))
    repeat {
      var current: CFIndex = 0
      guard AXUIElementGetAttributeValueCount(root, "AXChildren" as CFString, &current) == .success,
        current == count else { return }
      Thread.sleep(forTimeInterval: 0.002)
    } while ContinuousClock.now < deadline
  }

  func nativeButton(_ id: String) -> Bool {
    guard let item = items[id], item.data["role"] as? String == "push-button",
      let parent = item.data["parent"] as? String, let container = items[parent],
      CFEqual(container.node, root) else { return false }
    var settable = DarwinBoolean(false)
    return AXUIElementIsAttributeSettable(item.node, "AXFocused" as CFString, &settable) == .success
      && settable.boolValue
  }

  // A persistent toggle needs a different receipt from a disappearing button.
  func nativeToggle(_ id: String) -> Bool {
    guard nativeOnly, let item = items[id],
      ["radio-button","check-box"].contains(item.data["role"] as? String ?? ""),
      let checked = item.data["checked"] as? Bool,
      Self.read(item.node,"AXValue") as? Bool == checked else { return false }
    var settable = DarwinBoolean(false)
    return AXUIElementIsAttributeSettable(item.node, "AXFocused" as CFString, &settable) == .success
      && settable.boolValue
  }

  // Local foreground only. A process-directed space activates a focused
  // standard button without moving the cursor. Never retry after posting.
  func pressForeground(_ id: String, toggle: Bool = false, beforePost: () throws -> Void) throws {
    guard let item = items[id], (toggle ? nativeToggle(id) : item.data["role"] as? String == "push-button"),
      (item.data["actions"] as? [String])?.contains("invoke") == true
    else { throw Failure.invalid_action }
    try validateReference(item)
    guard AXUIElementSetAttributeValue(item.node, "AXFocused" as CFString, kCFBooleanTrue) == .success,
      let down = CGEvent(keyboardEventSource: nil, virtualKey: 49, keyDown: true),
      let up = CGEvent(keyboardEventSource: nil, virtualKey: 49, keyDown: false)
    else { throw Failure.action_failed }
    try validateReference(item)
    let previous = item.data["checked"] as? Bool
    if toggle {
      guard let previous, Self.read(item.node,"AXValue") as? Bool == previous else { throw Failure.stale_controls }
    }
    try beforePost()
    guard let focus = Self.read(app, "AXFocusedUIElement"), CFEqual(focus, item.node),
      Self.read(item.node,"AXFocused") as? Bool == true else { throw Failure.stale_controls }
    down.flags = []
    up.flags = []
    down.postToPid(pid)
    up.postToPid(pid)
    if toggle, let previous {
      let deadline = ContinuousClock.now.advanced(by: .milliseconds(300))
      repeat {
        if Self.read(item.node,"AXValue") as? Bool == !previous {
          do {
            try validateReference(item)
            try beforePost()
            guard Self.read(item.node,"AXValue") as? Bool == !previous else {
              throw Failure.outcome_unknown
            }
          } catch { throw Failure.outcome_unknown }
          return
        }
        Thread.sleep(forTimeInterval: 0.003)
      } while ContinuousClock.now < deadline
      throw Failure.outcome_unknown
    }
    // A staged action must retire the old button. Wait on that reference
    // only. Never turn a transient read error into a positive acknowledgment.
    let deadline = ContinuousClock.now.advanced(by: .milliseconds(300))
    var pause = 0.001
    repeat {
      var owner: CFTypeRef?
      let status = AXUIElementCopyAttributeValue(item.node, "AXWindow" as CFString, &owner)
      if status == .invalidUIElement || status == .noValue { return }
      if status == .success, let owner, !CFEqual(owner, root) { throw Failure.window_changed }
      Thread.sleep(forTimeInterval: pause)
      pause = min(pause * 2, 0.008)
    } while ContinuousClock.now < deadline
    throw Failure.outcome_unknown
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

  // Only for an explicitly scoped, local AX session with a short-lived table.
  func checkWindow(_ window:Object, background: Bool = false) throws {
    // During activation AppKit can briefly return no application. Only
    // re-read missing metadata. Never wait out a known change of owner.
    var candidate = NSRunningApplication(processIdentifier: pid)
    var active = NSWorkspace.shared.frontmostApplication?.processIdentifier
    for delay in [0.002, 0.004, 0.008, 0.016] {
      if candidate != nil && active != nil { break }
      guard !background, candidate?.isTerminated != true,
        active == nil || active == pid else { throw Failure.window_changed }
      Thread.sleep(forTimeInterval: delay)
      candidate = NSRunningApplication(processIdentifier: pid)
      active = NSWorkspace.shared.frontmostApplication?.processIdentifier
    }
    guard let running = candidate, !running.isTerminated, let front = active
    else { throw Failure.window_changed }
    if background {
      guard !running.isActive, front != pid else { throw PilotError.user_takeover }
    } else {
      guard running.isActive, front == pid,
        let focused = Self.read(app,"AXFocusedWindow"), CFEqual(focused,root)
      else { throw PilotError.user_takeover }
    }
    if let pinnedSubtitle, Self.read(root,"AXTitle") as? String != pinnedSubtitle { throw Failure.window_changed }
    guard let box = Self.rect(root), NSDictionary(dictionary:metadata(box)).isEqual(to:window),
      let data = CGWindowListCopyWindowInfo(.optionIncludingWindow, windowID) as? [[String:Any]],
      let row = data.first, row["kCGWindowOwnerPID"] as? Int32 == pid,
      row["kCGWindowNumber"] as? UInt32 == windowID, row["kCGWindowIsOnscreen"] as? Bool == true,
      (row["kCGWindowName"] as? String ?? "") == title,
      let frame = row["kCGWindowBounds"] as? NSDictionary,
      CGRect(dictionaryRepresentation:frame)?.integral == box else {throw Failure.window_changed}
  }
  private func validateReference(_ item: Item) throws {
    let n = item.node
    guard let box = Self.rect(root) else {throw Failure.window_changed}
    var owner:pid_t = 0
    guard AXUIElementGetPid(n, &owner) == .success, owner == pid,
      let (kind,ownerWindow) = Self.publicIdentity(n),
      kind == item.data["ax_role"] as? String,
      ["AXButton","AXTextField"].contains(kind) ||
        (nativeOnly && ["AXRadioButton","AXCheckBox","AXTextArea"].contains(kind)),
      let window = ownerWindow, CFEqual(window,root) else {throw Failure.stale_controls}
    let fields = Self.metadataFields(n)
    guard enabled(n,kind,fields),
      let frame = Self.rect(fields["AXPosition"],fields["AXSize"]), box.contains(frame),
      Self.numbers(frame) == item.data["rect"] as? [Int] else {throw Failure.stale_controls}
    let name = ["AXTitle","AXDescription","AXPlaceholderValue"].lazy.compactMap {fields[$0] as? String}.first{!$0.isEmpty} ?? editorID(n,kind)
    guard let name, !name.isEmpty, name == item.data["name"] as? String else {throw Failure.stale_controls}
  }

  func changedLabel(_ expected: String, prior: [Object], current: [Object]) -> Bool {
    let matches = current.filter { $0["role"] as? String == "label" && $0["name"] as? String == expected }
    guard nativeOnly, matches.count == 1, let id = matches[0]["id"] as? String,
      prior.contains(where: { $0["id"] as? String == id }),
      !prior.contains(where: { $0["name"] as? String == expected }),
      let item = items[id], let (role, owner) = Self.publicIdentity(item.node),
      role == "AXStaticText", let owner, CFEqual(owner,root),
      let raw = Self.read(item.node, "AXValue") as? String,
      raw.utf8.elementsEqual(expected.utf8) else { return false }
    return true
  }

  func checkField(_ id:String, value:String) throws {
    guard let item = items[id], ["text","text-area"].contains(item.data["role"] as? String ?? "") else {throw Failure.stale_controls}
    try validateReference(item)
    guard Self.read(item.node,"AXValue") as? String == value else {throw Failure.stale_controls}
  }

  func act(_ id: String, op: String, value: String?) throws {
    try act(id, op: op, value: value, pixels: true)
  }

  func act(_ id: String, op: String, value: String?, pixels: Bool, background: Bool = false) throws {
    guard let previous = items[id] else { throw Failure.stale_controls }
    let current: Item
    if pixels {
      _ = try snapshot()
      guard let refreshed = items[id], CFEqual(refreshed.node, previous.node),
        NSDictionary(dictionary: previous.data).isEqual(to: refreshed.data)
      else { throw Failure.stale_controls }
      current = refreshed
    } else {
      try validateReference(previous)
      current = previous
    }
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
      // SwiftUI may acknowledge AXValue without updating the bound model.
      // Insert through the editor only when insertion replaces the whole value.
      let field = current.node
      let empty = Self.read(field, "AXValue") as? String == ""
      guard pixels || empty else { throw Failure.stale_controls }
      let borrowFocus = !background && empty && current.data["focused"] as? Bool == false
      if borrowFocus {
        _ = AXUIElementSetAttributeValue(field, "AXFocused" as CFString, kCFBooleanTrue)
        guard Self.read(field, "AXValue") as? String == "" else { throw Failure.stale_controls }
      }
      var editable = DarwinBoolean(false)
      let insert = !background && empty &&
        AXUIElementIsAttributeSettable(field, "AXSelectedText" as CFString, &editable) == .success &&
        editable.boolValue
      let key = insert ? "AXSelectedText" : "AXValue"
      status = AXUIElementSetAttributeValue(field, key as CFString, value as CFString)
      guard status == .success else { throw Failure.outcome_unknown }
      // Chromium may publish AXValue after the renderer has handled the edit.
      // Wait for the same element without ever reissuing the mutation.
      for attempt in 0...10 {
        if Self.read(field, "AXValue") as? String == value { break }
        guard background, attempt < 10 else { throw Failure.outcome_unknown }
        Thread.sleep(forTimeInterval: 0.01)
      }
      if pixels && borrowFocus && Self.read(field, "AXFocused") as? Bool == true {
        // A newly focused editor animates its focus ring and blinks its caret.
        // Select the inserted value so the next frame can be checked exactly.
        var range = CFRange(location: 0, length: value.utf16.count)
        if let selection = AXValueCreate(.cfRange, &range) {
          _ = AXUIElementSetAttributeValue(field, "AXSelectedTextRange" as CFString, selection)
        }
        editorSettlesAt = .now.advanced(by: .milliseconds(420))
      }
    default: throw Failure.invalid_action
    }
    guard status == .success else { throw Failure.outcome_unknown }
  }
}

// Document-bound AX session. No DevTools port, clipboard or global key events.
extension AXTarget {
  @MainActor final class WebSession {
    private let target: AXTarget
    private let writable: Bool
    private let document: AXUIElement
    let url: String
    private var frame: (String, ContinuousClock.Instant)?
    private var stopped = false

    // Never send the URL, AX references or native identifiers to a viewer.
    struct Identity: Equatable {
      let address: String
      let elements: [AXUIElement]
    }
    private(set) var identity: Identity?
    private let guided: Bool
    init(_ target: AXTarget, write: Bool, guided: Bool = false) throws {
      self.guided = guided
      guard let bundle = NSRunningApplication(processIdentifier: target.pid)?.bundleIdentifier,
        guided ? MacDesktopFocus.browsers.contains(bundle) : bundle == "com.google.Chrome"
        else { throw Failure.invalid_action }
      self.target = target
      writable = write
      let (area, address) = try target.webDocument()
      document = area
      url = address
    }

    private func check() throws {
      guard !stopped, LocalDisplay.unlocked(),
        !CGEventSource.keyState(.combinedSessionState, key: 53) else { throw PilotError.stopped }
      let (current, address) = try target.webDocument()
      guard CFEqual(document,current), url == address else { throw Failure.window_changed }
    }

    func command(_ req: Object) throws -> Object {
      let prior = frame
      frame = nil
      guard let op = req["op"] as? String else { throw Failure.invalid_action }
      if op == "handoff", req.count == 1 {
        stopped = true
        return ["ok":true,"revoked":true]
      }
      try check()
      if op == "observe", req.count == 1 {
        var r = try target.snapshot(document: document, guidedWeb:guided)
        if guided, let rows = r["controls"] as? [Object] {
          let nodes = try rows.map { row -> AXUIElement in
            guard let key = row["id"] as? String, let node = target.items[key]?.node
              else { throw Failure.stale_controls }
            return node
          }
          identity = Identity(address:url, elements:[document] + nodes)
        }
        try check()
        let token = UUID().uuidString
        if writable { frame = (token,.now) }
        r["frame"] = token
        r["ok"] = true
        r["writable"] = writable
        r["scope"] = "web"
        return r
      }
      guard writable else { throw PilotError.read_only }
      guard let (token,at) = prior, req["frame"] as? String == token,
        at.duration(to:.now) < .seconds(15) else { throw PilotError.expired_frame }
      guard let id = req["id"] as? String, let before = target.items[id],
        (before.data["actions"] as? [String])?.contains(op) == true,
        (op == "invoke" && req.count == 3) || (["set_text","insert_text"].contains(op) && req.count == 4) ||
        (["replace_text","replace_input"].contains(op) && req.count == 5)
      else { throw Failure.invalid_action }
      _ = try target.snapshot(document: document, guidedWeb:guided)
      guard let item = target.items[id], CFEqual(before.node,item.node),
        NSDictionary(dictionary:before.data).isEqual(to:item.data)
      else { throw Failure.stale_controls }
      try check()
      guard at.duration(to:.now) < .seconds(15) else { throw PilotError.expired_frame }
      if op == "invoke" {
        guard AXUIElementPerformAction(item.node,"AXPress" as CFString) == .success
          else { throw Failure.outcome_unknown }
        return ["ok":true,"posted":true]
      }
      guard let value = req["value"] as? String, (1...4096).contains(value.utf8.count),
        value.unicodeScalars.allSatisfy({ scalar in
          if scalar == "\n" { return ["set_text","replace_text"].contains(op) && item.data["role"] as? String == "text-area" }
          return !CharacterSet.controlCharacters.union(.newlines).contains(scalar)
        }) else { throw Failure.invalid_text }
      // The renderer can acknowledge a setter before updating the backing field.
      // Never clear the editor first. Compare the actual UTF-8 sequence, not
      // Swift's canonical equivalence, immediately before the single AX write.
      let expected: String
      if op == "replace_text" || op == "replace_input" {
        guard let old = req["expected"] as? String, (1...16384).contains(old.utf8.count)
          else { throw Failure.invalid_text }
        expected = old
      } else {
        expected = ""
      }
      guard let actual = AXTarget.read(item.node,"AXValue") as? String,
        actual.utf8.elementsEqual(expected.utf8) else { throw Failure.stale_controls }
      if actual.utf8.elementsEqual(value.utf8) {
        return ["ok":true,"verified":true,"unchanged":true]
      }
      if op == "insert_text" || op == "replace_input" {
        try target.insertWebText(item.node, value, replacing:expected, check:check)
      } else if AXUIElementSetAttributeValue(item.node,"AXValue" as CFString,value as CFString) != .success {
        throw Failure.outcome_unknown
      }
      for i in 0...15 {
        if i > 0 { Thread.sleep(forTimeInterval:0.012) }
        if let readback = AXTarget.read(item.node,"AXValue") as? String, readback.utf8.elementsEqual(value.utf8) {
          do { try check() } catch { throw Failure.outcome_unknown }
          return ["ok":true,"verified":true]
        }
      }
      throw Failure.outcome_unknown
    }
  }

  // For contenteditable and JS editors that need real text input events.
  // A failed edit is never retried using another mechanism.
  private func insertWebText(_ node: AXUIElement, _ text: String, replacing original: String, check: () throws -> Void) throws {
    var chunks: [String] = []
    var chunk = ""
    for character in text {
      guard character.utf16.count <= 16 else { throw Failure.invalid_text }
      if chunk.utf16.count + character.utf16.count > 16 {
        chunks.append(chunk)
        chunk = ""
      }
      chunk.append(character)
    }
    chunks.append(chunk)
    guard CGPreflightPostEventAccess(),
      AXUIElementSetAttributeValue(node,"AXFocused" as CFString,kCFBooleanTrue) == .success
    else { throw Failure.action_failed }
    if !original.isEmpty {
      try check()
      var range = CFRange(location: 0, length: original.utf16.count)
      guard let selection = AXValueCreate(.cfRange,&range),
        AXUIElementSetAttributeValue(node,"AXSelectedTextRange" as CFString,selection) == .success
      else { throw Failure.stale_controls }
    }
    var expected = ""
    let deadline = ContinuousClock.now.advanced(by: .seconds(10))
    for part in chunks {
      let failure: Failure = expected.isEmpty ? .stale_controls : .outcome_unknown
      do { try check() } catch {
        if expected.isEmpty { throw error }
        throw Failure.outcome_unknown
      }
      guard ContinuousClock.now < deadline,
        CGEventSource.flagsState(.combinedSessionState).intersection([.maskCommand,.maskControl,.maskAlternate]).isEmpty,
        let window = Self.read(app,"AXFocusedWindow"), CFEqual(window,root),
        let focused = Self.read(app,"AXFocusedUIElement"), CFEqual(focused,node),
        let role = Self.read(node,"AXRole") as? String, ["AXTextArea","AXTextField"].contains(role),
        Self.isPublic(node,role),
        let actual = Self.read(node,"AXValue") as? String,
        actual.utf8.elementsEqual((expected.isEmpty ? original : expected).utf8),
        let down = CGEvent(keyboardEventSource:nil,virtualKey:0,keyDown:true),
        let up = CGEvent(keyboardEventSource:nil,virtualKey:0,keyDown:false)
      else { throw failure }
      if expected.isEmpty && !original.isEmpty {
        guard let selected = Self.read(node,"AXSelectedText") as? String,
          selected.utf8.elementsEqual(original.utf8) else { throw Failure.stale_controls }
      }
      let units = Array(part.utf16)
      for event in [down,up] {
        event.flags = []
        event.keyboardSetUnicodeString(stringLength:units.count,unicodeString:units)
        event.postToPid(pid)
      }
      expected += part
      for attempt in 0...20 {
        if Self.read(node,"AXValue") as? String == expected { break }
        guard attempt < 20 else { throw Failure.outcome_unknown }
        Thread.sleep(forTimeInterval:0.008)
      }
    }
  }

  private func webDocument() throws -> (AXUIElement,String) {
    _ = try bounds()
    guard LocalDisplay.unlocked(), let focused = Self.read(app,"AXFocusedWindow"), CFEqual(focused,root),
      try DesktopWindows.visible().first?["xid"] as? UInt32 == windowID
    else { throw PilotError.user_takeover }
    var stack = [root], budget = 512
    var result: (AXUIElement,String)?
    while let node = stack.popLast() {
      budget -= 1
      guard let kind = Self.read(node,"AXRole") as? String,
        Self.isPublic(node,kind) else { continue }
      if kind == "AXWebArea" {
        guard let area = Self.rect(node), area.width > 1, area.height > 1 else { continue }
        guard result == nil, let address = Self.read(node,"AXURL") as? URL,
          ["https","http","file"].contains(address.scheme ?? "") else { throw Failure.ambiguous_window }
        result = (node,address.absoluteString)
      } else {
        stack += try Self.children(node,budget:budget-stack.count)
      }
    }
    guard let result else { throw Failure.stale_controls }
    return result
  }
}
