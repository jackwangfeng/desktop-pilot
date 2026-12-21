import AppKit

/// A changing accessibility subtree must never block a read-only stream or
/// enable an action. Exercise the odd dimensions of the failing window.
@main struct ReadOnlyTest {
  @MainActor final class ChangingWindow: Target {
    var pointer: [Any]? = [1,1,0,0,"AAAA/w=="]
    func cursorPacket() -> [Any]? { pointer }
    var scans = 0
    var inputs = 0
    var width = 723
    func remoteInput(_ event: Object) throws {
      guard event["key"] as? String == "enter" else { throw PilotError.invalid_action }
      inputs += 1
    }
    func info() throws -> Object {
      ["xid": 77, "pid": 42, "title": "Fixture", "rect": [0, 0, width, 805]]
    }
    func snapshot() throws -> Object {
      scans += 1
      return ["window": try info(), "controls": [["id":"label","name":String(scans)]]]
    }
    func grab() async throws -> CGImage {
      let space = CGColorSpaceCreateDeviceRGB()
      let canvas = CGContext(data:nil, width:723, height:805, bitsPerComponent:8,
        bytesPerRow:0, space:space, bitmapInfo:CGImageAlphaInfo.noneSkipLast.rawValue)!
      canvas.setFillColor(CGColor(gray:0.5,alpha:1))
      canvas.fill(CGRect(x:0,y:0,width:723,height:805))
      return canvas.makeImage()!
    }
    func act(_ id: String, op: String, value: String?) throws { fatalError("unexpected write") }
  }
  @MainActor static func main() async throws {
    let window = ChangingWindow()
    let normal = LiveSession(window,write:true)
    let unstable = await normal.dispatch(["op":"live"])
    precondition(unstable["error"] as? String == "unstable_window")
    let view = LiveSession(window,write:true,pixelsOnly:true)
    for index in 0..<6 {
      let reply = await view.dispatch(["op":"live","base":index])
      precondition(reply["cursor"] == nil)
      let packet = reply["video"] as! Object
      precondition(packet["kind"] as? String == (index == 0 ? "full" : "same"))
      precondition(reply["frame"] == nil && (reply["controls"] as? [Object])?.isEmpty == true)
    }
    for op in ["invoke","set_text","select_window","focus_window","list_windows"] {
      let r = await view.dispatch(["op":op])
      precondition(r["error"] as? String == "read_only")
    }
    precondition(window.scans == 2)
    let event: Object = ["kind": "key", "key": "enter"]
    let denied = await view.dispatch(["op":"live","base":6,"input":[event]])
    precondition(denied["error"] as? String == "read_only" && window.inputs == 0)
    let control = LiveSession(window, write:false, pixelsOnly:true, remoteControl:true)
    let first = await control.dispatch(["op":"live"])
    precondition(first["control"] as? Bool == true && first["frame"] == nil)
    let request: Object = ["op":"live","base":1,"input":[event]]
    let sent = await control.dispatch(request)
    precondition(sent["inputOk"] as? Bool == true && window.inputs == 1)
    let replay = await control.dispatch(request)
    precondition(replay["inputOk"] as? Bool == false && window.inputs == 1)
    window.width += 1
    let resized = await control.dispatch(["op":"live","base":3,"input":[event]])
    precondition(resized["inputOk"] as? Bool == false && window.inputs == 1)
    control.stop()
    let refused = await control.dispatch(["op":"live","base":4,"input":[event]])
    precondition(refused["error"] as? String == "stopped" && window.inputs == 1)
    print("PASS explicit input permission, replay, resize and stop")
    window.width = 723
    let screen = LiveSession(window, write:false, pixelsOnly:true, remoteControl:true, entireDesktop:true)
    let a = await screen.dispatch(["op":"live"])
    let b = await screen.dispatch(["op":"live","base":1])
    precondition((a["cursor"] as? NSArray)?.count == 5 && b["cursor"] == nil)
    window.pointer = [1,1,0,0,"/////w=="]
    let c = await screen.dispatch(["op":"live","base":2])
    precondition((c["video"] as? Object)?["kind"] as? String == "same" && c["cursor"] != nil)
    screen.disconnect()
    let d = await screen.dispatch(["op":"live"])
    precondition(d["cursor"] != nil)
    window.pointer = nil
    let e = await screen.dispatch(["op":"live","base":4])
    precondition((e["cursor"] as? NSArray)?.count == 0)
    print("PASS cursor change, unchanged image, reconnect and reset")
    view.stop()
    let stopped = await view.dispatch(["op":"live"])
    precondition(stopped["error"] as? String == "stopped")
    print("PASS 723x805 changing controls: action gate unchanged, six lossless frames, no leases")
  }
}
