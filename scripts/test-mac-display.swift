// Compile as main.swift with the embedded host sources, as in test-mac-display.sh.
// Exercise the desktop observer with a local demo target. No real desktop
// capture, network listeners or changes to monitor settings are needed.
import AppKit

MainActor.assumeIsolated {
  let application = NSApplication.shared
  application.setActivationPolicy(.accessory)
  application.finishLaunching()
  let board = NSPasteboard.withUniqueName()
  defer { board.releaseGlobally() }
  func copyForTest(_ text: String) {
    board.clearContents()
    board.setString(text, forType: .string)
  }
  copyForTest("old")
  let changes = ClipboardChanges(board)
  precondition(changes.take(excluding: nil) == nil)
  copyForTest("中文🙂")
  precondition(changes.take(excluding: nil) == "中文🙂")
  precondition(changes.take(excluding: nil) == nil)
  copyForTest("hidden")
  board.setData(Data(), forType: .init("org.nspasteboard.ConcealedType"))
  precondition(changes.take(excluding: nil) == nil)
  copyForTest("pilot+tls://private")
  precondition(changes.take(excluding: nil) == nil)
  var events: [CGEvent] = []
  try! DesktopTarget.dispatch(["kind":"shortcut", "key":"c"],
    box: CGRect(x:0,y:0,width:100,height:100),width:100,height:100) { events.append($0) }
  precondition(events.map(\.type) == [.keyDown,.keyUp] && events.allSatisfy {
    $0.flags.contains(.maskCommand) && $0.getIntegerValueField(.keyboardEventKeycode) == 8
  })
  print("PASS: Command+C events and private pasteboard changes")
  let host = App()
  host.applicationDidFinishLaunching(Notification(name: NSApplication.didFinishLaunchingNotification))
  let layout = DesktopTarget.Display.available()
  precondition(!layout.isEmpty)
  precondition(DesktopTarget.Display.matchesCurrentLayout(Array(layout.reversed())))
  precondition(!DesktopTarget.Display.matchesCurrentLayout(Array(layout.dropLast())))
  precondition(!DesktopTarget.Display.matchesCurrentLayout(layout + [layout[0]]))
  host.picker.selectItem(at: 1)
  host.selection()
  let session = LiveSession(host.demo, write: false)
  host.active = session
  host.observeDisplayChanges()
  let mainWindow = NSWindow(contentRect: NSRect(x: 300, y: 200, width: 400, height: 220),
    styleMask: [.titled, .miniaturizable], backing: .buffered, defer: false)
  mainWindow.title = "DesktopPilot · 最小化回归测试"
  mainWindow.makeKeyAndOrderFront(nil)
  RunLoop.current.run(until: Date().addingTimeInterval(0.4))
  mainWindow.miniaturize(nil)
  RunLoop.current.run(until: Date().addingTimeInterval(0.8))
  precondition(mainWindow.isMiniaturized)
  // A Dock resize can post this even on systems where ordinary minimize does not.
  for _ in 0..<3 {
    NotificationCenter.default.post(name: NSApplication.didChangeScreenParametersNotification, object: application)
  }
  guard host.active === session else { print("FAIL: Dock notification ended desktop sharing"); exit(1) }
  mainWindow.deminiaturize(nil)
  RunLoop.current.run(until: Date().addingTimeInterval(0.8))
  precondition(!mainWindow.isMiniaturized && host.active === session)
  host.stop()
  precondition(host.active == nil)
  print("PASS: desktop session survives minimize, Dock notifications and restore")
}

MainActor.assumeIsolated {
  typealias Display = DesktopTarget.Display
  func panel(_ id: UInt32, primary: Bool = true, virtual: Bool = false, width: Int = 1920) -> Display {
    Display(id: id, bounds: CGRect(x: 0, y: 0, width: width, height: 1080),
      vendor: virtual ? 0x756e6b6e : 42, model: virtual ? 0x76697274 : 16,
      serial: virtual ? 0 : id, rotation: 0, pixelWidth: width, pixelHeight: 1080,
      primary: primary)
  }
  let screen = panel(1), other = panel(2), virtual = panel(10, virtual: true)
  let resized = panel(1, width: 1280)
  precondition(screen.replacement(in: [], singleAtStart: true) == nil)
  precondition(screen.replacement(in: [virtual], singleAtStart: true) == virtual)
  precondition(virtual.replacement(in: [screen], singleAtStart: true) == screen)
  precondition(screen.replacement(in: [resized, other], singleAtStart: false) == resized)
  precondition(screen.replacement(in: [other], singleAtStart: true) == nil)
  precondition(screen.replacement(in: [virtual], singleAtStart: false) == nil)
  precondition(panel(2, primary: false).replacement(in: [screen], singleAtStart: false) == nil)
  print("PASS: single display unplug, virtual desktop, replug, resize and secondary isolation")

  let dir = "/tmp/PilotMulti-" + UUID().uuidString
  precondition(mkdir(dir,0o700)==0)
  let socketPath = dir + "/live.sock"
  let session = LiveSession(Demo(),write:false,pixelsOnly:true,remoteControl:true,entireDesktop:true)
  let streams = LocalSocket.Streams(request:{ fd,req in await session.view(fd,req) },closed:{ fd in session.removeViewer(fd) })
  let server = try! LocalSocket(path:socketPath, streams:streams) { _ in fatalError("not a shared session") }
  let probe = Process()
  probe.executableURL = URL(fileURLWithPath:"/usr/bin/python3")
  probe.arguments = ["-c","""
import json,sys,socket
def start():
    c=socket.socket(socket.AF_UNIX)
    c.settimeout(4)
    c.connect(sys.argv[1])
    return c,c.makefile("rb")
def read(pair,base):
    s,r=pair
    s.sendall(json.dumps(dict(op="live",base=base)).encode()+bytes([10]))
    return json.loads(r.readline())["video"]
peers=[start() for _ in range(4)]
for p in peers:
    assert read(p,None)["seq"]==1
for p in peers:
    assert read(p,1)["seq"]==2
c,r=peers.pop(0)
r.close()
c.close()
for _ in range(5):
    c,r=start()
    assert read((c,r),None)["seq"]==1
    r.close()
    c.close()
for p in peers:
    assert read(p,2)["seq"]==3
""",socketPath]
  try! probe.run()
  while probe.isRunning { RunLoop.current.run(until: Date().addingTimeInterval(0.05)) }
  server.stop()
  session.stop()
  rmdir(dir)
  precondition(probe.terminationStatus==0)
  print("PASS: four Mac streams, independent frame bases and repeated reconnects")

  var done = false
  Task { @MainActor in
    let original = Demo()
    let session = LiveSession(original, write: false, pixelsOnly: true, remoteControl: true, entireDesktop: true)
    let first = await session.dispatch(["op":"live"])
    let seq = (first["video"] as! Object)["seq"] as! NSNumber
    session.pauseDisplay()
    let waiting = Task { @MainActor in
      await session.dispatch(["op":"live","base":seq,"input":[["kind":"move","x":1,"y":1]]])
    }
    try? await Task.sleep(nanoseconds: 150_000_000)
    session.resumeDisplay(original)
    let result = await waiting.value
    let video = result["video"] as! Object
    precondition(result["inputOk"] as? Bool == false && video["kind"] as? String == "full")
    precondition((video["seq"] as! NSNumber).intValue > seq.intValue)
    session.pauseDisplay()
    session.stop()
    session.resumeDisplay(original)
    let afterStop = await session.dispatch(["op":"live"])
    precondition(afterStop["ok"] as? Bool == false)
    print("PASS: pending frame survives handoff, full refresh, stale input rejected, stop is final")
    done = true
  }
  let deadline = Date().addingTimeInterval(6)
  while !done && Date() < deadline { RunLoop.current.run(until: Date().addingTimeInterval(0.05)) }
  precondition(done)
}
