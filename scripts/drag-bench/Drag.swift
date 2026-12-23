import AppKit

// This marker exists only for the duration of the test. No global event tap.
final class Marker: NSView {
  override func draw(_ dirtyRect: NSRect) {
    NSColor.white.setFill()
    bounds.fill()
    NSColor.blue.setFill()
    NSRect(x:0,y:400,width:860,height:100).fill()
    for (n,c) in [NSColor.red,.green,.blue,.white,.blue,.green,.red,.white].enumerated() {
      c.setFill()
      NSRect(x:CGFloat(60+24*n),y:400,width:24,height:100).fill()
    }
    for i in 0..<14 {
      ("DesktopPilot   ·   Drag latency test   0123456789   清晰度测试    \(i)" as NSString)
        .draw(at: NSPoint(x:22,y:CGFloat(27*i+10)), withAttributes:[.font:NSFont.systemFont(ofSize:18),.foregroundColor:NSColor.black])
    }
  }
  override func mouseDown(with event:NSEvent) {
    guard let window else { return }
    print("drag",window.frame.origin.x)
    window.performDrag(with:event)
  }
}
let app = NSApplication.shared
app.setActivationPolicy(.accessory)
let marker = NSPanel(contentRect:NSRect(x:240,y:260,width:860,height:500),
  styleMask:[.nonactivatingPanel,.borderless],backing:.buffered,defer:false)
marker.contentView = Marker(frame:marker.frame)
marker.level = .floating
marker.hidesOnDeactivate = false
marker.collectionBehavior = [.canJoinAllSpaces,.fullScreenAuxiliary]
marker.orderFrontRegardless()
RunLoop.main.add(Timer(timeInterval:32,repeats:false) {_ in
  print("end",marker.frame.origin.x)
  app.terminate(nil)
},forMode:.common)
app.run()
