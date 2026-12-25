import AppKit

@main struct DesktopTest {
  @MainActor static func main() async throws {
    _ = NSApplication.shared
    let pointers = [NSCursor.arrow, .iBeam, .pointingHand, .crosshair, .openHand, .resizeLeftRight]
    var originals = Set<String>()
    for pointer in pointers {
      let shape = DesktopTarget.cursorPacket(pointer)!
      let w = shape[0] as! Int, h = shape[1] as! Int
      let bytes = Data(base64Encoded:shape[4] as! String)!
      precondition(bytes.count == w*h*4 && bytes.contains { $0 != 0 })
      precondition(shape[2] as! Int == Int(pointer.hotSpot.x.rounded()))
      precondition(shape[3] as! Int == Int(pointer.hotSpot.y.rounded()))
      originals.insert(shape[4] as! String)
    }
    precondition(originals.count == pointers.count)
    precondition(DesktopTarget.cursorPacket(nil) == nil)
    print("PASS cursor images and hotspots", pointers.count, "system available", DesktopTarget.cursorPacket(NSCursor.currentSystem) != nil)
    let fullHD = CGSize(width: 1920, height: 1080)
    precondition(DesktopTarget.resolution(fullHD, hd: true) == (1920,1080))
    precondition(DesktopTarget.resolution(fullHD, hd: false) == (1600,900))
    precondition(DesktopTarget.resolution(CGSize(width:3840,height:2160), hd:true) == (2560,1440))
    var events = [CGEvent]()
    let displays = DesktopTarget.Display.available()
    precondition(displays.contains(where: { $0.primary }))
    for d in displays {
      let current = try DesktopTarget.Display(d.id)
      precondition(current == d)
    }
    // Retina secondary display above and to the left of the main screen.
    let secondary = CGRect(x: -1280, y: -800, width: 1280, height: 800)
    for (x,y) in [(0,0),(2559,1599)] {
      try DesktopTarget.dispatch(["kind":"move","x":x,"y":y], box:secondary, width:2560,height:1600) {
        events.append($0)
      }
    }
    precondition(events.map(\.location) == [CGPoint(x:-1280,y:-800),CGPoint(x:-1,y:-1)])
    print("PASS enumerated", displays.count, "displays, negative origin and Retina mapping")
    let drag = DesktopTarget.DragState()
    func send(_ event: Object) throws {
      events.removeAll()
      try DesktopTarget.dispatch(event, box: CGRect(x: 0, y: 0, width: 2560, height: 1440),
        width: 1600, height: 900, drag: drag) { events.append($0) }
    }
    print("Selectable input sources:",DesktopTarget.keyboardSources().count)
    for (usage, code) in [(17,45),(12,34),(11,4),(4,0),(18,31),(44,49),(30,18),(42,51)] {
      try send(["kind":"physical","usage":usage,"shift":false])
      precondition(events.map(\.type) == [.keyDown,.keyUp])
      precondition(events.allSatisfy { $0.getIntegerValueField(.keyboardEventKeycode) == Int64(code) })
    }
    try send(["kind":"physical","usage":54,"shift":true])
    precondition(events[0].flags.contains(.maskShift))
    try send(["kind":"move","x":1599,"y":899])
    precondition(events.count == 1 && events[0].location == CGPoint(x:2559,y:1439))
    try send(["kind":"click","x":800,"y":450,"count":2,"button":"left"])
    precondition(events.map(\.type) == [.leftMouseDown,.leftMouseUp,.leftMouseDown,.leftMouseUp])
    precondition(events[0].location == CGPoint(x:1280,y:720))
    try send(["kind":"second","x":800,"y":450])
    precondition(events.map(\.type) == [.leftMouseDown,.leftMouseUp])
    precondition(events.allSatisfy { $0.getIntegerValueField(.mouseEventClickState) == 2 })
    try send(["kind":"down","x":100,"y":50])
    precondition(events.map(\.type) == [.leftMouseDown])
    try send(["kind":"down","x":100,"y":50])
    precondition(events.isEmpty)
    try send(["kind":"dragMove","x":300,"y":150])
    precondition(events.map(\.type) == [.leftMouseDragged])
    try send(["kind":"up","x":400,"y":200])
    precondition(events.map(\.type) == [.leftMouseUp])
    precondition(events.first?.location == CGPoint(x:640,y:320))
    try send(["kind":"up","x":400,"y":200])
    precondition(events.isEmpty)
    do {
      try send(["kind":"dragMove","x":100,"y":50])
      fatalError("orphan drag")
    } catch PilotError.invalid_action { precondition(events.isEmpty) }
    try send(["kind":"down","x":100,"y":50])
    drag.release()
    drag.release()
    precondition(events.map(\.type) == [.leftMouseDown,.leftMouseUp])
    try send(["kind":"down","x":100,"y":50])
    try await Task.sleep(nanoseconds: 1_000_000_000)
    try send(["kind":"dragMove","x":100,"y":50])
    try await Task.sleep(nanoseconds: 700_000_000)
    precondition(events.isEmpty)
    try await Task.sleep(nanoseconds: 1_100_000_000)
    precondition(events.map(\.type) == [.leftMouseUp])
    precondition(events.first?.location == CGPoint(x:160,y:80))
    try send(["kind":"drag","x":0,"y":0,"toX":1599,"toY":899])
    precondition(events.count == 14 && events.first?.type == .leftMouseDown &&
      events.last?.type == .leftMouseUp && events.last?.location == CGPoint(x:2559,y:1439))
    precondition(Set(MacDesktopFocus.apps.keys) == ["textedit","terminal","calculator","finder","safari"])
    precondition(MacDesktopFocus.perform(["kind":"openApp","app":"/tmp/test.app"]) == "unsupported_input")
    for (key,code) in [("n",45), ("space",49)] {
      try send(["kind":"shortcut","key":key])
      precondition(events.map(\.type) == [.keyDown,.keyUp])
      precondition(events.allSatisfy { $0.flags.contains(.maskCommand) &&
        $0.getIntegerValueField(.keyboardEventKeycode) == code })
    }
    try send(["kind":"shortcut","key":"tab"])
    precondition(events.map(\.type) == [.keyDown,.keyUp] && events[0].flags.contains(.maskCommand))
    try send(["kind":"text","text":"测试"])
    precondition(events.map(\.type) == [.keyDown,.keyUp])
    try send(["kind":"scroll","x":10,"y":20,"dy":60])
    precondition(events.first?.type == .scrollWheel)
    do {
      try send(["kind":"drag","x":0,"y":0,"toX":1600,"toY":0])
      fatalError("out of bounds drag")
    } catch PilotError.invalid_action { precondition(events.isEmpty) }
    print("PASS desktop mapping, mouse, drag, shortcut, text, scroll and invalid coordinates")
  }
}
