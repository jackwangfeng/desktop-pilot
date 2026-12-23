// Test-only foreground target. No networking or clipboard changes.
import Cocoa
let app = NSApplication.shared
app.setActivationPolicy(.regular)
let screen = NSScreen.main!.frame
let w = NSWindow(contentRect: NSRect(x:screen.midX-210,y:screen.midY-110,width:420,height:220),
  styleMask:[.titled],backing:.buffered,defer:false)
w.title="DesktopPilot local timing test"
w.level = .floating
let label=NSTextField(labelWithString:"Offline timing test")
label.frame=NSRect(x:30,y:45,width:340,height:24)
w.contentView!.addSubview(label)
let indicator=NSView(frame:NSRect(x:160,y:75,width:100,height:90))
indicator.wantsLayer=true
w.contentView!.addSubview(indicator)
let colors:[NSColor]=[.blue,.orange,.green,.purple,.cyan]
var stage=0
var count=0
func draw(){
 w.backgroundColor=NSColor(srgbRed:0.15,green:0.25,blue:0.45,alpha:1)
 indicator.layer!.backgroundColor=colors[stage].cgColor
 label.stringValue="Offline test  •  \(count)  •  \(stage)"
}
func report(_ s:String){ print(s);fflush(stdout) }
let monitor=NSEvent.addLocalMonitorForEvents(matching:.keyDown){e in
 guard w.isKeyWindow else{return e}
 let keys:[UInt16]=[124,125,123,126]
 if e.keyCode == keys[stage] && !e.isARepeat {
  stage += 1
  if stage==4 {stage=0;count+=1;report("receipt \(count)")}
  draw()
 } else {report("stopped");app.terminate(nil)}
 return nil
}
draw()
w.makeKeyAndOrderFront(nil)
app.activate(ignoringOtherApps:true)
Timer.scheduledTimer(withTimeInterval:60,repeats:false){_ in app.terminate(nil)}
DispatchQueue.global().async {
 _ = readLine()
 DispatchQueue.main.async {app.terminate(nil)}
}
report("ready")
app.run()
