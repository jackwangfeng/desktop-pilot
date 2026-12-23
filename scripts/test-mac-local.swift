// Run as main.swift alongside the embedded host. No real input or capture.
import AppKit

MainActor.assumeIsolated {
  let ctx = CGContext(data: nil, width: 80, height: 60, bitsPerComponent: 8, bytesPerRow: 320,
    space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
  ctx.setFillColor(CGColor.black)
  ctx.fill(CGRect(x:0,y:0,width:80,height:60))
  let old = ctx.makeImage()!
  ctx.setFillColor(CGColor.white)
  ctx.fill(CGRect(x:0,y:59,width:1,height:1))
  let next = ctx.makeImage()!
  precondition(!LocalDisplay.matches(old,next,0,0))
  precondition(LocalDisplay.matches(old,next,79,59))
  precondition(!LocalDisplay.matches(old,next,80,60))

  let bounds = CGRect(x:-1440,y:0,width:1440,height:900)
  var events: [CGEvent] = []
  @MainActor func send(_ event: Object) throws {
    try DesktopTarget.dispatch(event,box:bounds,width:2880,height:1800) {events.append($0)}
  }
  try! send(["kind":"click","x":2879,"y":1799,"count":2,"button":"left"])
  precondition(events.map(\.type) == [.leftMouseDown,.leftMouseUp,.leftMouseDown,.leftMouseUp])
  precondition(events.allSatisfy { $0.location == CGPoint(x:-1,y:899) })
  events.removeAll()
  try! send(["kind":"drag","x":0,"y":0,"toX":1440,"toY":900])
  precondition(events.first?.location == CGPoint(x:-1440,y:0))
  precondition(events.last?.type == .leftMouseUp && events.last?.location == CGPoint(x:-720,y:450))
  events.removeAll()
  try! send(["kind":"scroll","x":20,"y":20,"dy":120])
  precondition(events.first?.type == .scrollWheel && events.first?.location == CGPoint(x:-1430,y:10))
  print("PASS local pixel guards, double click, drag and scroll on scaled secondary display")
}
