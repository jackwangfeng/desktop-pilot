import AppKit
import ApplicationServices

// Desktop requests never go through the single-window control protocol.
@MainActor final class LocalDisplay {
  let target: DesktopTarget
  let writable: Bool
  private var last: CGImage?

  init(_ display: DesktopTarget.Display, write: Bool) throws {
    target = try DesktopTarget(display: display, showCursor: false)
    target.setHD(true, quality: 2160)
    writable = write
  }

  static func unlocked() -> Bool {
    guard let state = CGSessionCopyCurrentDictionary() as? [String:Any] else { return false }
    return state["CGSSessionScreenIsLocked"] as? Bool != true &&
      state[kCGSessionOnConsoleKey as String] as? Bool == true
  }

  // Compare only the 25x25 target, so unrelated clocks and videos can change.
  static func matches(_ old: CGImage, _ new: CGImage, _ x: Int, _ y: Int) -> Bool {
    guard old.width == new.width, old.height == new.height,
      (0..<old.width).contains(x), (0..<old.height).contains(y) else { return false }
    let box = CGRect(x: x-12, y: y-12, width: 25, height: 25)
      .intersection(CGRect(x: 0, y: 0, width: old.width, height: old.height))
    guard let a = old.cropping(to: box), let b = new.cropping(to: box) else { return false }
    func pixels(_ image: CGImage) -> Data? {
      guard let ctx = CGContext(data: nil, width: image.width, height: image.height,
        bitsPerComponent: 8, bytesPerRow: image.width*4, space: CGColorSpaceCreateDeviceRGB(),
        bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue), let p = ctx.data else { return nil }
      ctx.draw(image, in: CGRect(origin: .zero, size: box.size))
      return Data(bytes: p, count: image.width*image.height*4)
    }
    guard let first = pixels(a) else { return false }
    return first == pixels(b)
  }

  func dispatch(_ req: Object) async -> Object {
    let prior = last
    last = nil
    do {
      guard Self.unlocked() else { throw PilotError.stopped }
      if req["op"] as? String == "observe" {
        let image = try await target.grab()
        guard Self.unlocked() else { throw PilotError.stopped }
        var result: Object = ["ok": true, "width": image.width, "height": image.height]
        if req["image"] as? Bool == true {
          guard let png = NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:])
            else { throw PilotError.unstable_window }
          result["png_base64"] = png.base64EncodedString()
        }
        if writable { last = image }
        return result
      }
      guard writable else { throw PilotError.read_only }
      guard let prior else { throw PilotError.expired_frame }
      guard req["op"] as? String == "pointer", let event = req["event"] as? Object,
        let kind = event["kind"] as? String, ["move","click","scroll","drag"].contains(kind)
      else { throw PilotError.invalid_action }
      if kind != "move" {
        let current = try await target.grab()
        func check(_ x: String, _ y: String) throws {
          guard let px = event[x] as? Int, let py = event[y] as? Int,
            Self.matches(prior, current, px, py) else { throw PilotError.stale_image }
        }
        try check("x","y")
        if kind == "drag" { try check("toX","toY") }
      }
      guard Self.unlocked(), !CGEventSource.keyState(.combinedSessionState, key: 53)
        else { throw PilotError.stopped }
      try target.remoteInput(event)
      return ["ok":true]
    } catch {
      return ["ok":false, "error":(error as? PilotError)?.rawValue ?? "desktop_unavailable"]
    }
  }
}

// pilot-cli makes serialized calls on its main thread. No App delegate, host
// listener or share is started. AXTarget pins one AX window for the session.
@MainActor private enum LocalHost {
  static var session: LiveSession?
  static var desktop: LocalDisplay?

  static func request(_ req: Object) -> Object {
    let op = req["op"] as? String
    if op == "close" {
      desktop?.target.endCapture()
      desktop = nil
      session?.stop()
      session = nil
      return ["ok": true]
    }
    if op == "displays" {
      let displays: [Object] = DesktopTarget.Display.available().map { display in
        ["key": String(display.id), "primary": display.primary,
         "size": [display.pixelWidth,display.pixelHeight],
         "origin": [Int(display.bounds.minX),Int(display.bounds.minY)]]
      }
      return ["ok":true,"displays":displays]
    }
    if op != "open_desktop" && desktop == nil && !AXIsProcessTrusted() { return ["ok": false, "error": "accessibility_denied"] }
    guard CGPreflightScreenCaptureAccess() else {
      return ["ok": false, "error": "screen_recording_denied"]
    }
    do {
      switch op {
      case "open_desktop":
        guard session == nil, desktop == nil, let write = req["write"] as? Bool,
          LocalDisplay.unlocked() else { throw PilotError.stopped }
        if write && (!AXIsProcessTrusted() || !CGPreflightPostEventAccess()) {
          return ["ok":false,"error":"accessibility_denied"]
        }
        let id = req["key"] is NSNull ? CGMainDisplayID() : req["key"] as? UInt32
        guard let id else { throw PilotError.invalid_action }
        desktop = try LocalDisplay(DesktopTarget.Display(id), write: write)
        return ["ok":true]
      case "discover":
        return ["ok": true, "windows": try DesktopWindows.visible(), "writable": false]
      case "open":
        guard session == nil, desktop == nil, let id = req["xid"] as? UInt32,
          let write = req["write"] as? Bool else { throw PilotError.invalid_action }
        let target = try DesktopWindows.scope.resolve(id)
        guard let rect = try target.info()["rect"] as? [Int], rect.count == 4,
          (1...1600).contains(rect[2]), (1...1200).contains(rect[3])
        else { throw PilotError.unsupported_window_size }
        session = LiveSession(target, write: write)
        return ["ok": true]
      default:
        guard session != nil || desktop != nil else { throw PilotError.stopped }
        var result: Object?
        Task { @MainActor in
          if let desktop {
            result = await desktop.dispatch(req)
          } else if let session {
            result = await session.dispatch(req)
          } else {
            result = ["ok":false,"error":"stopped"]
          }
          CFRunLoopStop(CFRunLoopGetMain())
        }
        // ScreenCaptureKit is asynchronous and AX runs on the main actor.
        while result == nil { CFRunLoopRun() }
        return result!
      }
    } catch {
      return ["ok": false, "error": (error as? PilotError)?.rawValue ?? "window_unavailable"]
    }
  }
}

@_cdecl("dp_local_request")
public func dpLocalRequest(_ raw: UnsafePointer<CChar>?) -> UnsafeMutablePointer<CChar>? {
  guard Thread.isMainThread, let raw else { return nil }
  let response: String? = MainActor.assumeIsolated {
    autoreleasepool {
      guard let req = try? JSONSerialization.jsonObject(with: Data(bytes: raw, count: strlen(raw))) as? Object,
        let data = try? JSONSerialization.data(withJSONObject: LocalHost.request(req))
      else { return nil }
      return String(decoding: data, as: UTF8.self)
    }
  }
  return response.flatMap { strdup($0) }
}

@_cdecl("dp_local_free")
public func dpLocalFree(_ ptr: UnsafeMutablePointer<CChar>?) { free(ptr) }
