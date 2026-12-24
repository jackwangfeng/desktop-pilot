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
  private var previous: (seq: UInt64, width: Int, height: Int, time: TimeInterval)?
  private let writable: Bool
  private let scope: WindowScope?
  private var advertised: [UInt32: Object] = [:]
  private var current: UInt32?
  var onSelection: ((Object) -> Void)?
  private var reads = 0
  private var stopped = false

  init(_ target: Target, write: Bool, scope: WindowScope? = nil, pixelsOnly: Bool = false,
       remoteControl: Bool = false, entireDesktop: Bool = false) {
    self.entireDesktop = pixelsOnly && entireDesktop
    self.remoteControl = pixelsOnly && remoteControl
    self.pixelsOnly = pixelsOnly
    self.scope = pixelsOnly ? nil : scope
    writable = write && !pixelsOnly
    current = ((try? target.info())?["xid"] as? NSNumber)?.uint32Value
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

  // Only human LAN shares use this path. Each socket has independent image,
  // cursor, drag and sequence state. A closed fd is released before reuse.
  func view(_ fd: Int32, _ request: Object) async -> Object {
    guard pixelsOnly, !stopped else { return ["ok":false, "error":"stopped"] }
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

  func removeViewer(_ fd: Int32) { viewers.removeValue(forKey: fd)?.stop() }

  func disconnect() {
    displayGeneration = UInt64.random(in: 1...UInt64.max)
    (target as? DesktopTarget)?.endCapture()
    core.clearSurface()
    lastCursor = nil
    previous = nil
    target.releaseInput()
  }

  private(set) var displayPaused = false
  private var needsFullFrame = false

  func pauseDisplay() {
    guard entireDesktop, !stopped, !displayPaused else { return }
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
    core.reset()
  }

  private func windows() throws -> Object {
    let entries = try scope?.list() ?? [target.info()]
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
    guard let rect = info["rect"] as? [Int], rect.count == 4,
      (1...1600).contains(rect[2]), (1...1200).contains(rect[3])
    else { throw PilotError.unsupported_window_size }
    target = candidate
    current = id
    onSelection?(info)
    return ["ok": true, "window": info]
  }

  // LAN viewing needs no AX snapshot or action token. The target's grab()
  // still checks the pinned window identity and geometry around capture.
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
    var accepted: Bool?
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
          for event in events {
            guard !stopped, let rect = try target.info()["rect"] as? [Int], rect.count == 4,
              rect[2] == last.width, rect[3] == last.height else { throw PilotError.stale_image }
            if switching {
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
    if accepted == false { target.releaseInput() }
    let fast = hd && req["fastDesktop"] as? Bool == true
    if let screen = target as? DesktopTarget {
      let run = fast && req["locked"] as? Bool != true &&
        ProcessInfo.processInfo.environment["PILOT_STREAM"] != "0"
      if !run && screen.continuous { screen.endCapture() }
      screen.continuous = run
    }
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
  // Only local control sessions can opt into following newly revealed buttons.
  private let followsAX = ProcessInfo.processInfo.environment["PILOT_AX_TRANSITIONS"] == "1"
  private let stagesAX: [String]? = ProcessInfo.processInfo.environment["PILOT_FORM_STAGES"]
    .flatMap { try? JSONDecoder().decode([String].self,from:Data($0.utf8)) }
  // HID counters reveal no key values. Foreground input cancels this task,
  // even if the user stops typing before model inference finishes.
  private let backgroundAX = ProcessInfo.processInfo.environment["PILOT_AX_BACKGROUND"] == "1"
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
  private var formActionTimes: [Double] = []
  // AX access has already been checked by Local. Overlap the remaining
  // permission probes with read-only AX work. Join before returning any
  // controls or changing focus, without yielding the session to another call.
  private final class Preflight: @unchecked Sendable {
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

  func dispatchAX(_ req: Object) -> Object {
    do {
      guard !stopped, LocalDisplay.unlocked(), let ax = target as? AXTarget,
        let op = req["op"] as? String else { throw PilotError.stopped }
      try checkTakeover()
      let screen = Preflight { CGPreflightScreenCaptureAccess() }
      let post = canPostButtons && op == "invoke" ? Preflight { CGPreflightPostEventAccess() } : nil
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
          canPostButtons = ax.prepareButtonKeys(bundle: buttonBundle)
        }
        if cold && !followsAX {
          _ = try ax.snapshot()
          RunLoop.current.run(until: Date(timeIntervalSinceNow:0.14))
        }
        var first = try ax.snapshot()
        var next = try ax.snapshot()
        // A ready form needs no warm-up. Retry a cold, incomplete
        // or changing AX tree once, still requiring two matching snapshots.
        if cold && followsAX {
          let ready = (first["controls"] as? [Object])?.contains {
            ($0["actions"] as? [String])?.isEmpty == false
          } ?? false
          if !ready || !NSDictionary(dictionary:first).isEqual(to:next) {
            RunLoop.current.run(until: Date(timeIntervalSinceNow:0.14))
            first = try ax.snapshot()
            next = try ax.snapshot()
          }
        }
        if canPostButtons && submittedAX && !NSDictionary(dictionary:first).isEqual(to:next) {
          first = next
          next = try ax.snapshot()
        }
        guard NSDictionary(dictionary:first).isEqual(to:next) else { throw PilotError.unstable_window }
        state = first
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
      guard screen.result() else { throw AXTarget.Failure.screen_recording_denied }
      var reply = try core.processAX(["request":command, "state":state])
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
      if let post, ax.nativeButton(id), post.result() {
        try ax.pressForeground(id) {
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
      formActionTimes.append((ProcessInfo.processInfo.systemUptime - started) * 1000)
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
      let image = try await target.grab()
      guard !stopped else { throw PilotError.stopped }
      let after = try target.snapshot()
      reads += 1
      let reply = try core.process(
        image,
        [
          "request": req, "state": before, "after": after, "reads": reads, "damage": false,
        ])
      guard reply["execute"] as? Bool == true else { return reply }
      guard reply["ok"] as? Bool == true, let id = reply["id"] as? String,
        let op = reply["op"] as? String
      else { throw PilotError.invalid_action }
      try target.act(id, op: op, value: reply["value"] as? String)
      return ["ok": true]
    } catch {
      core.reset()
      return ["ok": false, "error": (error as? PilotError)?.rawValue ?? "target_unavailable"]
    }
  }
}
