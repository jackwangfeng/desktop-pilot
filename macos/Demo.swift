import AppKit

@MainActor final class Demo: Target {
  let view = NSView(frame: NSRect(x: 0, y: 0, width: 620, height: 360))
  let number = String(Int.random(in: 100000...999999))
  let ticket = NSTextField(labelWithString: "")
  let field = NSTextField()
  let button = NSButton(title: "Verify", target: nil, action: nil)
  let status = NSTextField(labelWithString: "Waiting")
  let title: String
  init(title: String = "DesktopPilot Demo") {
    self.title = title
    view.wantsLayer = true
    view.layer?.backgroundColor = NSColor.white.cgColor
    let label = NSTextField(labelWithString: "REMOTE TICKET")
    label.font = .systemFont(ofSize: 14, weight: .semibold)
    ticket.stringValue = number
    ticket.font = .monospacedDigitSystemFont(ofSize: 44, weight: .bold)
    status.font = .systemFont(ofSize: 17, weight: .medium)
    for t in [label, ticket, status] {
      t.textColor = .init(calibratedRed: 0.10, green: 0.19, blue: 0.29, alpha: 1)
      t.alignment = .center
    }
    view.appearance = NSAppearance(named: .aqua)
    field.font = .systemFont(ofSize: 22)
    field.placeholderString = "Ticket number"
    field.alignment = .center
    button.bezelStyle = .rounded
    button.controlSize = .large
    button.target = self
    button.action = #selector(verify)
    for (item, y, h) in [
      (label as NSView, 292, 24), (ticket, 217, 64), (field, 154, 36), (button, 86, 44),
      (status, 32, 32),
    ] {
      item.frame = NSRect(x: 95, y: y, width: 430, height: h)
      view.addSubview(item)
    }
  }

  @objc func verify() {
    let ok = field.stringValue == number
    status.stringValue = ok ? "Verified" : "Incorrect"
    status.textColor = ok ? .systemGreen : .systemRed
  }

  // Only the ticket widgets are shared. Never inject events into the host panel.
  private var editing = false
  func remoteInput(_ event: Object) throws {
    switch event["kind"] as? String {
    case "click":
      guard let x = event["x"] as? Int, let y = event["y"] as? Int,
        event["button"] as? String == "left" else { throw PilotError.invalid_action }
      let point = NSPoint(x: x, y: 359 - y)
      editing = field.frame.contains(point)
      if button.frame.contains(point) { verify() }
    case "text":
      guard editing, let text = event["text"] as? String, text.utf8.count <= 32,
        field.stringValue.count + text.count <= 64 else { throw PilotError.invalid_action }
      field.stringValue += text
    case "key":
      guard editing else { throw PilotError.invalid_action }
      switch event["key"] as? String {
      case "backspace": field.stringValue = String(field.stringValue.dropLast())
      case "enter": verify()
      default: throw PilotError.invalid_action
      }
    default: throw PilotError.invalid_action
    }
  }

  func snapshot() throws -> Object {
    var items: [Object] = [
      ["id": "root", "parent": NSNull(), "index": 0, "depth": 0, "role": "window",
       "name": title, "container": true, "enabled": true, "focused": false, "checked": false,
       "actions": [String](), "rect": [0, 0, 620, 360]]
    ]
    func item(_ v: NSView, _ id: String, _ role: String, _ name: String, _ actions: [String]) {
      let r = v.frame
      items.append([
        "parent": "root", "index": items.count - 1, "depth": 1, "container": false,
        "id": id, "name": name, "role": role, "actions": actions, "enabled": true,
        "focused": false, "checked": false,
        "rect": [Int(r.minX), 360 - Int(r.maxY), Int(r.width), Int(r.height)],
      ])
    }
    item(ticket, "ticket", "label", number, [])
    item(field, "field", "text", "Ticket number", ["set_text"])
    item(button, "verify", "push-button", "Verify", ["invoke"])
    item(status, "result", "label", status.stringValue, [])
    return ["window": try info(), "controls": items]
  }

  func focus() throws {
    guard let window = view.window else { throw PilotError.stopped }
    #if EMBEDDED
    // The simulated controls work offscreen. Never reopen a dismissed sheet.
    if !window.isVisible { return }
    #endif
    NSApp.activate(ignoringOtherApps: true)
    window.makeKeyAndOrderFront(nil)
  }

  func info() throws -> Object {
    guard let window = view.window else { throw PilotError.stopped }
    #if !EMBEDDED
    guard window.isVisible else { throw PilotError.stopped }
    #endif
    return [
      "title": title, "xid": UInt32(window.windowNumber), "pid": getpid(),
      "rect": [0, 0, 620, 360],
    ]
  }

  func grab() async throws -> CGImage {
    view.layoutSubtreeIfNeeded()
    guard let rep = view.bitmapImageRepForCachingDisplay(in: view.bounds) else {
      throw PilotError.unstable_window
    }
    view.cacheDisplay(in: view.bounds, to: rep)
    guard let source = rep.cgImage,
      let ctx = CGContext(
        data: nil, width: 620, height: 360, bitsPerComponent: 8, bytesPerRow: 0,
        space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)
    else { throw PilotError.unstable_window }
    ctx.draw(source, in: view.bounds)
    guard let result = ctx.makeImage() else { throw PilotError.unstable_window }
    return result
  }

  func act(_ id: String, op: String, value: String?) throws {
    switch (id, op) {
    case ("field", "set_text"): field.stringValue = value ?? ""
    case ("verify", "invoke"): verify()
    default: throw PilotError.invalid_action
    }
  }
}
