import AppKit

typealias Object = [String: Any]
@MainActor protocol Target: AnyObject {
  func info() throws -> Object
  func focus() throws
  func remoteInput(_ event: Object) throws
  func setHD(_ enabled: Bool, quality: Int?)
  func releaseInput()
  func cursorPacket() -> [Any]?
  func snapshot() throws -> Object
  func grab() async throws -> CGImage
  func act(_ id: String, op: String, value: String?) throws
}

extension Target {
  func cursorPacket() -> [Any]? { nil }
  func releaseInput() {}
  func setHD(_ enabled: Bool, quality: Int?) {}
  func remoteInput(_ event: Object) throws { throw PilotError.read_only }
  func info() throws -> Object {
    guard let window = try snapshot()["window"] as? Object else { throw PilotError.stopped }
    return window
  }
  func focus() throws { throw PilotError.invalid_action }
}

/// Window discovery is supplied only by the explicitly chosen sharing scope.
@MainActor struct WindowScope {
  let name: String
  let list: () throws -> [Object]
  let resolve: (UInt32) throws -> Target
}

enum PilotError: String, Error {
  case user_takeover, unstable_window, stale_image, expired_frame, invalid_action, read_only, stopped,
    unsupported_window_size
}

@MainActor final class LiveSession {
  private var target: Target
  private var core: PilotCore
  private let pixelsOnly: Bool
  private let entireDesktop: Bool
  private let remoteControl: Bool
  private var lastCursor: NSArray?
  private var guidedWeb: AXTarget.WebSession?
  private var webIdentity: AXTarget.WebSession.Identity?
  private var webRevision: UInt64 = 0
  private var guidedWindow: LiveSession?
  private var requiredFocus: MacDesktopFocus?
  private var appFocus: MacDesktopFocus?
  private var focusEpoch: UInt64 = 0
  private var previous: (seq: UInt64, width: Int, height: Int, time: TimeInterval)?
  private let writable: Bool
  private let scope: WindowScope?
  private var advertised: [UInt32: Object] = [:]
  private var current: UInt32?
  var onSelection: ((Object) -> Void)?
  private var reads = 0
  private var stopped = false

  init(_ target: Target, write: Bool, scope: WindowScope? = nil, pixelsOnly: Bool = false,
       remoteControl: Bool = false, entireDesktop: Bool = false, nativeWindow: UInt32? = nil) {
    if nativeWindow != nil {
      followsAX = true
      backgroundAX = false
      stagesAX = nil
    }
    self.entireDesktop = pixelsOnly && entireDesktop
    self.remoteControl = pixelsOnly && remoteControl
    self.pixelsOnly = pixelsOnly
    self.scope = pixelsOnly ? nil : scope
    writable = write && !pixelsOnly
    current = nativeWindow ?? ((try? target.info())?["xid"] as? NSNumber)?.uint32Value
    self.target = target
    core = PilotCore(write: writable)
  }

  private var modeChange: DesktopTarget.ModeChange?
  private var quality: Int?
  var onModeChange: (() -> Void)?
  // A descriptor may be reused after reconnect. Invalidate outstanding grants
  // whenever capture is reset, even if the new display has the same dimensions.
  private var displayGeneration = UInt64.random(in: 1...UInt64.max)

  func directInput(_ generation: UInt64, _ width: Int, _ height: Int, _ events: [Object]?) -> Bool {
    guard let viewer = viewers.values.first(where: { $0.displayGeneration == generation }),
      viewer.remoteControl, viewer.entireDesktop, !viewer.stopped,
      let screen = viewer.target as? DesktopTarget else { return false }
    guard let events, !viewer.displayPaused, !displayPaused, !stopped,
      let last = viewer.previous, last.width == width, last.height == height,
      ProcessInfo.processInfo.systemUptime - last.time < 3,
      (1...8).contains(events.count) else {
      screen.releaseInput()
      return false
    }
    do {
      for event in events {
        guard let rect = try screen.info()["rect"] as? [Int], rect.count == 4,
          rect[2] == width, rect[3] == height else { throw PilotError.stale_image }
        try screen.remoteInput(event)
      }
      return true
    } catch {
      screen.releaseInput()
      return false
    }
  }

  private var viewers: [Int32: LiveSession] = [:]

  private var aiViewers: [Int32: LiveSession] = [:]
  private var sharedBounds: CGRect?

  private func inScope(_ row: Object) -> Bool {
    guard let bounds = sharedBounds else { return true }
    guard let r = row["rect"] as? [Int], r.count == 4, r[2] > 0, r[3] > 0 else { return false }
    return bounds.contains(CGRect(x: r[0], y: r[1], width: r[2], height: r[3]))
  }

  // Each password AI stream gets its own selection, frame leases and control tree.
  // Only human LAN shares use the pixel path. Each socket has independent image,
  // cursor, drag and sequence state. A closed fd is released before reuse.
  func view(_ fd: Int32, _ request: Object) async -> Object {
    guard pixelsOnly, !stopped else { return ["ok":false, "error":"stopped"] }
    if request["op"] as? String == "password_ai" {
      guard !displayPaused, request["locked"] as? Bool != true,
        viewers[fd] == nil, aiViewers[fd] == nil else { return ["ok":false] }
      let ai: LiveSession
      if let screen = target as? DesktopTarget {
        guard let copy = try? screen.forViewer() else { return ["ok":false] }
        ai = LiveSession(copy, write: remoteControl, scope: DesktopWindows.scope)
        ai.sharedBounds = screen.sharedBounds
      } else {
        ai = LiveSession(target, write: remoteControl)
      }
      aiViewers[fd] = ai
      return ["ok":true, "scope": ai.scope?.name ?? "single", "writable":ai.writable]
    }
    if let ai = aiViewers[fd] {
      guard !displayPaused, request["locked"] as? Bool != true else {
        ai.stop()
        return ["ok":false, "error":"stopped"]
      }
      return await ai.dispatch(request)
    }
    if viewers[fd] == nil {
      guard !displayPaused else { return ["ok":false, "error":"unstable_window"] }
      let capture: Target
      if let screen = target as? DesktopTarget {
        guard let copy = try? screen.forViewer() else { return ["ok":false,"error":"unstable_window"] }
        capture = copy
      } else { capture = target }
      viewers[fd] = LiveSession(capture, write: false, pixelsOnly: true,
        remoteControl: remoteControl, entireDesktop: entireDesktop)
    }
    viewers[fd]?.onModeChange = onModeChange
    return await viewers[fd]!.dispatch(request)
  }

  func removeViewer(_ fd: Int32) {
    aiViewers.removeValue(forKey: fd)?.stop()
    viewers.removeValue(forKey: fd)?.stop()
  }

  func disconnect() {
    displayGeneration = UInt64.random(in: 1...UInt64.max)
    (target as? DesktopTarget)?.endCapture()
    core.clearSurface()
    lastCursor = nil
    guidedWindow?.stop()
    guidedWindow = nil
    guidedWeb = nil
    webIdentity = nil
    previous = nil
    target.releaseInput()
  }

  private(set) var displayPaused = false
  private var needsFullFrame = false

  func pauseDisplay() {
    guard entireDesktop, !stopped, !displayPaused else { return }
    for ai in aiViewers.values { ai.stop() }
    for viewer in viewers.values { viewer.pauseDisplay() }
    displayPaused = true
    disconnect()
    core.reset()
    needsFullFrame = true
  }

  func resumeDisplay(_ replacement: Target) {
    guard displayPaused, !stopped else { return }
    for viewer in viewers.values {
      if let screen = replacement as? DesktopTarget {
        guard let copy = try? screen.forViewer() else { viewer.stop(); continue }
        viewer.resumeDisplay(copy)
      } else { viewer.resumeDisplay(replacement) }
    }
    target = replacement
    displayPaused = false
  }

  // Hold a live request across short hot-plug transitions. Keep the same
  // encoder sequence, but never reuse a delta or an input from the old screen.
  private func capture(hd: Bool) async throws -> CGImage {
    let deadline = ProcessInfo.processInfo.systemUptime + 4.5
    while !stopped {
      if !displayPaused {
        let source = target
        source.setHD(hd, quality: quality)
        do {
          let image = try await source.grab()
          if !stopped, !displayPaused, source === target { return image }
        } catch {
          if !entireDesktop || ProcessInfo.processInfo.systemUptime >= deadline { throw error }
        }
      }
      guard ProcessInfo.processInfo.systemUptime < deadline else { throw PilotError.unstable_window }
      try await Task.sleep(nanoseconds: 80_000_000)
    }
    throw PilotError.stopped
  }

  func stop() {
    disconnect()
    stopped = true
    for viewer in viewers.values { viewer.onModeChange = nil }
    if let change = modeChange {
      modeChange = nil
      if change.restore() { onModeChange?() }
    }
    for viewer in viewers.values { viewer.stop() }
    viewers.removeAll()
    for ai in aiViewers.values { ai.stop() }
    aiViewers.removeAll()
    core.reset()
  }

  private func windows() throws -> Object {
    let entries = try (scope?.list() ?? [target.info()]).filter { inScope($0) }
    advertised.removeAll()
    for entry in entries {
      if let id = (entry["xid"] as? NSNumber)?.uint32Value { advertised[id] = entry }
    }
    return ["ok": true, "scope": scope?.name ?? "single", "writable": writable,
            "windows": entries, "selected": current.map { $0 as Any } ?? NSNull()]
  }

  private func select(_ req: Object) throws -> Object {
    // Reset both the one-use capability and the image/control baselines.
    core = PilotCore(write: writable)
    guard let number = req["xid"] as? NSNumber,
      CFGetTypeID(number) != CFBooleanGetTypeID(), let id = UInt32(number.stringValue), id > 0
    else { return ["ok": false, "error": "invalid_window"] }
    let candidate: Target
    if let scope {
      guard let expected = advertised[id] else { return ["ok": false, "error": "window_not_listed"] }
      candidate = try scope.resolve(id)
      let actual = try candidate.info()
      guard (actual["xid"] as? NSNumber)?.uint32Value == id, (actual["pid"] as? NSNumber)?.int32Value == (expected["pid"] as? NSNumber)?.int32Value,
        actual["title"] as? String == expected["title"] as? String
      else { return ["ok": false, "error": "window_changed"] }
    } else {
      guard current == id else { return ["ok": false, "error": "outside_scope"] }
      candidate = target
    }
    let info = try candidate.info()
    guard inScope(info), let rect = info["rect"] as? [Int], rect.count == 4,
      (1...1600).contains(rect[2]), (1...1200).contains(rect[3])
    else { throw PilotError.unsupported_window_size }
    target = candidate
    current = id
    onSelection?(info)
    return ["ok": true, "window": info]
  }

  // A guided viewer may borrow a window lease for the current foreground
  // window only. The regular window session checks pixels, identity and AX.
  private func inspectForeground(_ focus: MacDesktopFocus, screen: DesktopTarget) async -> Object? {
    guard let box = focus.bounds, screen.sharedBounds.contains(box),
      box.width > 0, box.height > 0, focus.browser || (box.width <= 1600 && box.height <= 1200),
      let windows = try? DesktopWindows.visible() else { return nil }
    let matches = windows.filter { row in
      guard row["pid"] as? Int32 == focus.pid, focus.browser || row["fits"] as? Bool == true,
        let r = row["rect"] as? [Int], r.count == 4 else { return false }
      return CGRect(x:r[0],y:r[1],width:r[2],height:r[3]) == box.integral
    }
    guard matches.count == 1, let row = matches.first, let id = row["xid"] as? UInt32,
      let title = row["title"] as? String, !title.isEmpty,
      let ax = try? AXTarget(pid:focus.pid,windowID:id,title:title), ax.ownsFocus(focus)
    else { return nil }
    if focus.browser {
      guard let web = try? AXTarget.WebSession(ax,write:true,guided:true),
        var tree = try? web.command(["op":"observe"]), !stopped, focus.matches(MacDesktopFocus())
        else { return nil }
      guard let identity = web.identity else { return nil }
      if identity != webIdentity {
        webIdentity = identity
        webRevision &+= 1
      }
      tree["revision"] = webRevision
      tree["web"] = true
      tree["controls_only"] = true
      guidedWeb = web
      return tree
    }
    let child = LiveSession(ax,write:true)
    child.sharedBounds = screen.sharedBounds
    child.requiredFocus = focus
    let result = await child.dispatch(["op":"live","controls_only":true])
    guard !stopped, result["ok"] as? Bool == true, focus.matches(MacDesktopFocus())
    else { return nil }
    guidedWindow = child
    return result
  }

  private func pixels(_ req: Object) async throws -> Object {
    guard req["op"] as? String == "live" else { throw PilotError.read_only }
    let hd = entireDesktop && req["hd"] as? Bool == true
    let requested = hd ? req["quality"] as? Int : nil
    if quality != requested {
      quality = requested
      disconnect()
      core.reset()
      needsFullFrame = true
    }
    target.setHD(hd, quality: quality)
    let appControl = entireDesktop && remoteControl && req["appControl"] as? Bool == true &&
      req["locked"] as? Bool != true && target is DesktopTarget
    let guided = appControl && req["guidedControls"] as? Bool == true
    var appError: String?
    var accepted: Bool?
    var editedField = false
    if let input = req["input"] {
      guard remoteControl else { throw PilotError.read_only }
      let last = previous
      previous = nil
      accepted = false
      if let last, let base = req["base"] as? NSNumber,
        CFGetTypeID(base) != CFBooleanGetTypeID(), UInt64(base.stringValue) == last.seq,
        ProcessInfo.processInfo.systemUptime - last.time < 3,
        let events = input as? [Object], (1...8).contains(events.count)
      {
        do {
          let switching = events.contains { $0["kind"] as? String == "resolution" }
          guard !switching || (entireDesktop && !displayPaused && events.count == 1)
          else { throw PilotError.invalid_action }
          for (index,event) in events.enumerated() {
            guard !stopped, let rect = try target.info()["rect"] as? [Int], rect.count == 4,
              rect[2] == last.width, rect[3] == last.height else { throw PilotError.stale_image }
            let kind = event["kind"] as? String ?? ""
            let appAction = kind == "openApp" || kind == "focusApp"
            if appControl && (appAction || ["key","text","pasteText","shortcut","physical"].contains(kind)) {
              guard appFocus?.matches(MacDesktopFocus()) == true else {
                if index == 0 { appError = "focus_changed" }
                throw PilotError.stale_image
              }
            }
            if kind == "control" {
              guard guided, events.count == 1,
                appFocus?.matches(MacDesktopFocus()) == true,
                let op = event["op"] as? String, ["invoke","set_text"].contains(op)
              else { appError = "focus_changed"; throw PilotError.stale_image }
              let result: Object
              if let web = guidedWeb {
                var command: Object = ["op":op]
                command["frame"] = event["frame"]
                command["id"] = event["id"]
                if op == "set_text" { command["value"] = event["value"] }
                do { result = try web.command(command) }
                catch AXTarget.Failure.stale_controls, AXTarget.Failure.window_changed {
                  appError = "stale_controls"
                  throw PilotError.stale_image
                }
              } else if let child = guidedWindow {
                result = await child.dispatch(event)
              } else { throw PilotError.stale_image }
              guard result["ok"] as? Bool == true else {
                if let error = result["error"] as? String,
                  ["stale_image","stale_controls","unstable_window","focus_changed"].contains(error) {
                  appError = error
                }
                throw PilotError.invalid_action
              }
              editedField = op == "set_text"
            } else if appAction {
              guard appControl && events.count == 1 else { throw PilotError.read_only }
              appError = MacDesktopFocus.perform(event)
              if appError != nil { throw PilotError.invalid_action }
            } else if switching {
              guard let screen = target as? DesktopTarget, let onModeChange,
                req["locked"] as? Bool != true else { throw PilotError.read_only }
              if try screen.switchMode(event, change: &modeChange) { onModeChange() }
            } else {
              if event["kind"] as? String == "pasteText" {
                guard entireDesktop, req["locked"] as? Bool != true else { throw PilotError.read_only }
              }
              try target.remoteInput(event)
            }
          }
          accepted = true
        } catch { accepted = false }
      }
    }
    guidedWindow?.stop()
    guidedWindow = nil
    guidedWeb = nil
    // The next inspection creates a new AXTarget, so the previous editor's
    // settle deadline won't carry over to its first capture.
    if editedField {
      try await Task.sleep(nanoseconds: 420_000_000)
      guard !stopped else { throw PilotError.stopped }
    }
    if accepted == false { target.releaseInput() }
    let fast = hd && req["fastDesktop"] as? Bool == true
    if let screen = target as? DesktopTarget {
      let run = fast && req["locked"] as? Bool != true &&
        ProcessInfo.processInfo.environment["PILOT_STREAM"] != "0"
      if !run && screen.continuous { screen.endCapture() }
      screen.continuous = run
    }
    let before = appControl ? MacDesktopFocus() : nil
    let image = try await capture(hd: hd)
    guard !stopped else { throw PilotError.stopped }
    let uhd = hd && quality == 2160
    guard image.width <= (uhd ? 3840 : hd ? 2560 : 1600),
      image.height <= (uhd ? 2160 : hd ? 1600 : 1200) else {
      throw PilotError.unsupported_window_size
    }
    var request: Object = ["op": "encode", "base": needsFullFrame ? NSNull() : (req["base"] ?? NSNull())]
    if fast {
      for key in ["fastDesktop", "motionCopy", "cacheBackground", "previewRepair", "compactPreview", "adaptiveMotion", "hardwarePreview"] {
        request[key] = req[key] as? Bool == true
      }
    }
    let reuse = fast && (target as? DesktopTarget)?.continuous == true
    var reply = try core.process(image, ["request": request], reuseSurface: reuse)
    needsFullFrame = false
    if entireDesktop {
      reply["desktop"] = true
      if req["locked"] as? Bool != true, let screen = target as? DesktopTarget {
        reply["displayModes"] = screen.modeInfo(&modeChange)
      }
    }
    if remoteControl, let packet = reply["video"] as? Object, let seq = packet["seq"] as? NSNumber {
      previous = (seq.uint64Value, image.width, image.height, ProcessInfo.processInfo.systemUptime)
      reply["control"] = true
      if entireDesktop {
        if appControl, let screen = target as? DesktopTarget {
          let current = MacDesktopFocus()
          reply["macApp"] = "other"
          reply["appError"] = appError
          if let current, current.matches(before) {
            if !current.matches(appFocus) { focusEpoch &+= 1 }
            appFocus = current
            if let rect = current.rect(screen.sharedBounds, image.width, image.height) {
              reply["macApp"] = current.name
              if current.browser {
                reply["browserRect"] = rect
                reply["focusEpoch"] = focusEpoch
              }
              if guided, let tree = await inspectForeground(current, screen:screen) {
                reply["guidedWindow"] = tree
                reply["focusEpoch"] = focusEpoch
              }
              if current.field != nil {
                reply["focusEpoch"] = focusEpoch
                reply["focusRect"] = rect
              }
            }
          } else { appFocus = nil }
        } else { appFocus = nil }
        reply["instant"] = true
        if req["nativeController"] as? Bool == true { reply["displayGeneration"] = displayGeneration }
        reply["ime"] = true
        if req["locked"] as? Bool != true, target is DesktopTarget {
          reply["pasteText"] = true
        }
        // Cursor state is independent of image deltas, even on a "same" frame.
        // Empty array explicitly resets a custom cursor. Omission means unchanged.
        let shape = (target.cursorPacket() ?? []) as NSArray
        if (req["base"] as? NSNumber) == nil || lastCursor != shape {
          reply["cursor"] = shape
          lastCursor = shape
        }
      }
      if let accepted { reply["inputOk"] = accepted }
    }
    reply["controls"] = [Object]()
    reply["window"] = ["title": "DesktopPilot", "rect": [0, 0, image.width, image.height], "xid": 0] as Object
    return reply
  }

  private var cachedAX: (Object, ContinuousClock.Instant)?
  // Only distinct empty fields in one short-lived AX table may precede submit.
  private var edited: [String:String] = [:]
  private var submittedAX = false
  private var pressedAX: [String] = []
  private var previousPress: (state: Object, until: ContinuousClock.Instant)?
  private var invocationCount = 0
  // Only local control sessions can opt into following newly revealed buttons.
  private var followsAX = ProcessInfo.processInfo.environment["PILOT_AX_TRANSITIONS"] == "1"
  private var stagesAX: [String]? = ProcessInfo.processInfo.environment["PILOT_FORM_STAGES"]
    .flatMap { try? JSONDecoder().decode([String].self,from:Data($0.utf8)) }
  // HID counters reveal no key values. Foreground input cancels this task,
  // even if the user stops typing before model inference finishes.
  private var backgroundAX = ProcessInfo.processInfo.environment["PILOT_AX_BACKGROUND"] == "1"
  private var inputBaseline: [UInt32]?
  private func checkTakeover() throws {
    guard followsAX, writable, !backgroundAX else { return }
    let kinds: [CGEventType] = [.mouseMoved, .leftMouseDown, .rightMouseDown, .otherMouseDown,
      .leftMouseDragged, .rightMouseDragged, .otherMouseDragged, .keyDown, .scrollWheel, .flagsChanged]
    let current = kinds.map { CGEventSource.counterForEventType(.hidSystemState, eventType: $0) }
    if let baseline = inputBaseline, baseline != current { throw PilotError.user_takeover }
    inputBaseline = current
  }
  private let buttonBundle = ProcessInfo.processInfo.environment["PILOT_AX_BUTTON_BUNDLE"]
  private var axCold = true
  private var canPostButtons = false
  private var lastUsedButtonKey = false
  private var formActionTimes: [Double] = []
  // AX access has already been checked by Local. Overlap the remaining
  // permission probes with read-only AX work. Join before returning any
  // controls or changing focus, without yielding the session to another call.
  final class Preflight: @unchecked Sendable {
    private let done = DispatchSemaphore(value: 0)
    private var allowed = false

    init(_ probe: @escaping @Sendable () -> Bool) {
      DispatchQueue.global(qos: .userInitiated).async { [self] in
        allowed = probe()
        done.signal()
      }
    }

    func result() -> Bool {
      done.wait()
      return allowed
    }
  }

  // One synchronous local operation. No callback to the caller between
  // selection and dispatch. A new request always starts a new preflight.
  func performNamed(_ req: Object) -> Object {
    let after = req["after_label"] as? String
    guard followsAX, writable, let name = req["name"] as? String, !name.isEmpty,
      let action = req["action"] as? String,
      (action == "invoke" && (req.count == 3 ||
        (req.count == 4 && after.map { !$0.isEmpty && $0.unicodeScalars.count < 256 } == true))) ||
      (action == "set_text" && req.count == 4 && req["value"] is String)
    else { return ["ok":false,"error":"invalid_action"] }
    // Start this step's event permission check in parallel with its AX
    // observation. The result never survives this synchronous request.
    let permission = action == "invoke" && !backgroundAX && buttonBundle != nil
      ? Preflight { CGPreflightPostEventAccess() } : nil
    for attempt in 0...1 {
      let observation = dispatchAX(["op":"live","controls_only":true], phase: .select, selection: name, receipt: after, waitForLayout: attempt > 0)
      guard observation["ok"] as? Bool == true else { return observation }
      guard let frame = observation["frame"] as? String,
        let controls = observation["controls"] as? [Object]
      else { return ["ok":false,"error":"invalid_observation"] }
      let matches = controls.filter {
        $0["name"] as? String == name && ($0["actions"] as? [String])?.contains(action) == true
      }
      if matches.isEmpty {
        guard attempt == 0, action == "invoke", lastUsedButtonKey, submittedAX
        else { return ["ok":false,"error":"control_not_ready"] }
        continue
      }
      guard matches.count == 1, let id = matches[0]["id"] as? String else {
        return ["ok":false,"error":"ambiguous_control"]
      }
      var command: Object = ["op":action,"id":id,"frame":frame]
      if action == "set_text" { command["value"] = req["value"] }
      if let after {
        // Only advance after a fresh, exact transition on a persistent label.
        // Keep the HID baseline, window, lease and total step limit intact.
        guard submittedAX, let press = previousPress, ContinuousClock.now < press.until,
          let prior = press.state["controls"] as? [Object],
          let rows = cachedAX?.0["controls"] as? [Object],
          let ax = target as? AXTarget, ax.changedLabel(after, prior:prior.filter { $0["role"] as? String == "label" }, current:rows)
        else { return ["ok":false,"error":"receipt_mismatch"] }
        pressedAX.removeAll()
      }
      // Still consume the Rust lease, recheck takeover, edited values, window,
      // focus and the selected AX reference. Never retry a dispatched action.
      return dispatchAX(command, phase: .consume, selection: name, receipt: after, postProbe: permission)
    }
    return ["ok":false,"error":"control_not_ready"]
  }

  func dispatchAX(_ req: Object) -> Object {
    dispatchAX(req, phase: .standalone)
  }

  private enum AXPhase { case standalone, select, consume }

  private func dispatchAX(_ req: Object, phase: AXPhase, selection: String? = nil, receipt: String? = nil, postProbe: Preflight? = nil, waitForLayout: Bool = false) -> Object {
    do {
      guard !stopped, LocalDisplay.unlocked(), let ax = target as? AXTarget,
        let op = req["op"] as? String else { throw PilotError.stopped }
      try checkTakeover()
      let screen = phase == .consume ? nil : Preflight { CGPreflightScreenCaptureAccess() }
      // Start this second observation's preflight before waiting for a
      // layout hint. Never carry permission between separate CLI requests.
      if waitForLayout {
        ax.waitForLayoutChange()
        guard LocalDisplay.unlocked() else { throw PilotError.stopped }
        try checkTakeover()
      }
      let post = canPostButtons && op == "invoke"
        ? (postProbe ?? Preflight { CGPreflightPostEventAccess() }) : nil
      var command = req
      switch op {
      case "live" where req["controls_only"] as? Bool == true: command = ["op":"observe"]
      case "verify_text" where followsAX && writable && !submittedAX:
        // Reuse the normal single-use lease and text authorization checks.
        // Never call act for this operation or return the text we read.
        command["op"] = "set_text"
      case "set_text", "invoke": break
      default: throw PilotError.invalid_action
      }
      let state: Object
      // A planner can spend most of the two-second lease filling a form.
      // Refresh only on a new observation, never while dispatching a write.
      if op == "live" && (submittedAX || followsAX) { cachedAX = nil }
      if op == "live", let (table,until) = cachedAX,
         ContinuousClock.now.advanced(by:.seconds(1)) >= until {
        guard let window = table["window"] as? Object else { throw PilotError.expired_frame }
        try ax.checkWindow(window, background: backgroundAX)
        for (field,text) in edited { try ax.checkField(field,value:text) }
        cachedAX = nil
      }
      if let (table,until) = cachedAX {
        guard ContinuousClock.now < until else { throw PilotError.expired_frame }
        state = table
      } else {
        guard op == "live" else { throw PilotError.expired_frame }
        let cold = axCold
        axCold = false
        if cold && followsAX && writable && !backgroundAX, let buttonBundle {
          // Named steps already start a fresh posting permission probe
          // before each button lookup. Do not request that permission on a
          // field-only step. Eligibility alone never authorizes a key event.
          canPostButtons = phase == .select
            ? (!buttonBundle.isEmpty && ax.bundleID == buttonBundle)
            : ax.prepareButtonKeys(bundle: buttonBundle)
        }
        if cold && !followsAX {
          _ = try ax.snapshot()
          RunLoop.current.run(until: Date(timeIntervalSinceNow:0.14))
        }
        let toolbarOnly = phase == .select && ProcessInfo.processInfo.environment["PILOT_AX_TOOLBAR_BUNDLE"] != nil
        if toolbarOnly {
          guard let bundle = ax.bundleID, !bundle.isEmpty,
            bundle == ProcessInfo.processInfo.environment["PILOT_AX_TOOLBAR_BUNDLE"]
          else { throw PilotError.invalid_action }
        }
        let baseline = receipt == nil || cold || phase != .select || !submittedAX ? nil : previousPress
        if let baseline, ContinuousClock.now >= baseline.until {
          return ["ok":false,"error":"receipt_mismatch"]
        }
        switch try ax.observations(toolbarOnly:toolbarOnly, named:selection, receipt:receipt, prior:baseline?.state) {
        case .transition(let fresh):
          state = fresh
        case .pair(var first, var next):
          // A transition during a named lookup can leave A != B. Try B,C
          // inside this read rather than starting another full request. Require
          // the same window, two equal complete snapshots and a fresh focus
          // check. No retry here can execute an action.
          var stable = NSDictionary(dictionary:first).isEqual(to:next)
          if phase == .select && !stable {
            guard let before = first["window"] as? Object, let after = next["window"] as? Object,
              NSDictionary(dictionary:before).isEqual(to:after) else { throw PilotError.unstable_window }
            first = next
            next = try ax.namedSnapshot(selection, toolbarOnly: toolbarOnly)
            stable = NSDictionary(dictionary:first).isEqual(to:next)
          }
          // A ready form needs no warm-up. Retry a cold, incomplete
          // or changing AX tree once, still requiring two matching snapshots.
          if cold && followsAX {
            let ready = (first["controls"] as? [Object])?.contains {
              ($0["actions"] as? [String])?.isEmpty == false
            } ?? false
            if !ready || !stable {
              RunLoop.current.run(until: Date(timeIntervalSinceNow:0.14))
              guard case let .pair(left,right) = try ax.observations(toolbarOnly:toolbarOnly, named:selection)
              else { throw PilotError.unstable_window }
              (first,next) = (left,right)
              stable = NSDictionary(dictionary:first).isEqual(to:next)
            }
          }
          if phase != .select && canPostButtons && submittedAX && !stable {
            first = next
            next = try ax.snapshot()
            stable = NSDictionary(dictionary:first).isEqual(to:next)
          }
          guard stable else { throw PilotError.unstable_window }
          state = first
        }
        if followsAX || !submittedAX || pressedAX.count < (stagesAX?.count ?? 0) {
          cachedAX = (state,.now.advanced(by:.seconds(2)))
        }
      }
      // Time window/target validation, Rust authorization and the AX call.
      // Print only after the receipt observation, outside both measured calls.
      let started = ProcessInfo.processInfo.systemUptime
      if op != "live" || (writable && followsAX) {
        guard let window = state["window"] as? Object else {throw PilotError.expired_frame}
        try ax.checkWindow(window, background: backgroundAX)
      }
      if let screen, !screen.result() { throw AXTarget.Failure.screen_recording_denied }
      // Only the synchronous named path has no caller between observe and
      // consume. Keep the complete fresh tree for transition guards,
      // but serialize just the window and ALL same-name rows for its lease.
      var leaseState = state
      if phase != .standalone, let selection, let rows = state["controls"] as? [Object] {
        leaseState["controls"] = rows.filter { $0["name"] as? String == selection }
      }
      var reply = try core.processAX(["request":command, "state":leaseState])
      if op == "live" {
        if submittedAX && !formActionTimes.isEmpty && !followsAX {
          fputs("form_native_ms=\(formActionTimes)\n", stderr)
          formActionTimes.removeAll()
        }
        reply["controls_only"] = true
        if followsAX, let started = ax.processStarted, var window = reply["window"] as? Object {
          window["process_started"] = started
          reply["window"] = window
        }
        return reply
      }
      guard reply["execute"] as? Bool == true, writable, reply["ok"] as? Bool == true,
        let id = reply["id"] as? String, reply["op"] as? String == (op == "verify_text" ? "set_text" : op) else {throw PilotError.invalid_action}
      if submittedAX && (op != "invoke" || (stagesAX == nil && !followsAX)) { throw PilotError.invalid_action }
      for (field,text) in edited {
        try ax.checkField(field,value:text)
      }
      if op == "invoke" {
        previousPress = nil
        if followsAX {
          guard invocationCount < 8 else { throw PilotError.invalid_action }
          invocationCount += 1
        }
        guard followsAX || !edited.isEmpty || submittedAX else { throw PilotError.invalid_action }
        if followsAX || stagesAX != nil {
          guard pressedAX.count < 8,
            let rows = state["controls"] as? [Object],
            let button = rows.first(where: { $0["id"] as? String == id }),
            let name = button["name"] as? String, !name.isEmpty,
            followsAX || stagesAX.map({ $0.count <= 7 && pressedAX.count < $0.count && name == $0[pressedAX.count] }) == true,
            !pressedAX.contains(name), !rows.contains(where: {
              $0["role"] as? String == "push-button" && pressedAX.contains($0["name"] as? String ?? "")
            }) else { throw PilotError.invalid_action }
          pressedAX.append(name)
        }
        submittedAX = true
        cachedAX = nil
      } else {
        guard edited.count < 7, edited[id] == nil, let value = reply["value"] as? String
          else { throw PilotError.invalid_action }
        edited[id] = value
      }
      try checkTakeover()
      guard let window = state["window"] as? Object else { throw PilotError.expired_frame }
      if op == "verify_text" {
        guard let expected = edited[id] else { throw PilotError.invalid_action }
        try ax.checkWindow(window, background: backgroundAX)
        try ax.checkField(id, value: expected)
        return ["ok":true, "verified":true]
      }
      let toggle = phase == .consume && op == "invoke" && canPostButtons
        && ProcessInfo.processInfo.environment["PILOT_AX_TOGGLE_KEYS"] == "1" && ax.nativeToggle(id)
      let usingKey = post.map { (toggle || ax.nativeButton(id)) && $0.result() } ?? false
      if usingKey {
        try ax.pressForeground(id, toggle: toggle) {
          try ax.checkWindow(window)
          try checkTakeover()
        }
        try checkTakeover()
        for (field, text) in edited { try ax.checkField(field, value: text) }
      } else {
        try ax.checkWindow(window, background: backgroundAX)
        try ax.act(id, op: op, value: reply["value"] as? String, pixels: false, background: backgroundAX)
      }
      if submittedAX { edited.removeAll() }
      lastUsedButtonKey = usingKey && !toggle
      formActionTimes.append((ProcessInfo.processInfo.systemUptime - started) * 1000)
      if phase == .consume && op == "invoke" {
        if !usingKey {
          previousPress = (state, .now.advanced(by:.seconds(2)))
        }
        return ["ok":true,"via":toggle && usingKey ? "toggle_key" : (usingKey ? "focused_key" : "ax_press")]
      }
      return ["ok": true]
    } catch {
      core.reset()
      cachedAX = nil
      if req["op"] as? String != "live" || (error as? PilotError) == .user_takeover { stopped = true }
      return ["ok":false, "error":(error as? PilotError)?.rawValue
        ?? (error as? AXTarget.Failure)?.rawValue ?? "target_unavailable"]
    }
  }

  func dispatch(_ req: Object) async -> Object {
    do {
      guard !stopped else { throw PilotError.stopped }
      if pixelsOnly { return try await pixels(req) }
      switch req["op"] as? String {
      case "list_windows": return try windows()
      case "select_window": return try select(req)
      case "focus_window":
        core = PilotCore(write: writable)
        guard writable else { throw PilotError.read_only }
        try target.focus()
        return ["ok": true, "window": try target.info()]
      case "live", "invoke", "set_text": break
      default: throw PilotError.invalid_action
      }
      let before = try target.snapshot()
      guard inScope(before["window"] as? Object ?? [:]) else { throw PilotError.stopped }
      var image = try await target.grab()
      guard !stopped else { throw PilotError.stopped }
      let focusedText = (before["controls"] as? [Object])?.contains {
        $0["focused"] as? Bool == true && ["text","text-area"].contains($0["role"] as? String ?? "")
      } == true
      if let requiredFocus, focusedText, req["op"] as? String != "live" {
        // Wait up to one blink for a fresh matching image, without sending
        // the action or changing the comparison baseline.
        for _ in 0..<8 {
          guard try core.differsFromCachedImage(image) else { break }
          try await Task.sleep(nanoseconds: 120_000_000)
          guard !stopped, LocalDisplay.unlocked(), requiredFocus.matches(MacDesktopFocus())
          else { return ["ok":false, "error":"focus_changed"] }
          image = try await target.grab()
          guard !stopped else { throw PilotError.stopped }
        }
      }
      let after = try target.snapshot()
      guard inScope(after["window"] as? Object ?? [:]) else { throw PilotError.stopped }
      reads += 1
      let reply = try core.process(
        image,
        [
          "request": req, "state": before, "after": after, "reads": reads, "damage": false,
        ], reuseSurface: requiredFocus != nil && focusedText && req["op"] as? String == "live")
      guard reply["execute"] as? Bool == true else { return reply }
      guard reply["ok"] as? Bool == true, let id = reply["id"] as? String,
        let op = reply["op"] as? String
      else { throw PilotError.invalid_action }
      if let requiredFocus, !requiredFocus.matches(MacDesktopFocus()) || !LocalDisplay.unlocked() {
        return ["ok":false,"error":"focus_changed"]
      }
      try target.act(id, op: op, value: reply["value"] as? String)
      return ["ok": true]
    } catch {
      core.reset()
      return ["ok": false, "error": (error as? PilotError)?.rawValue ?? "target_unavailable"]
    }
  }
}
