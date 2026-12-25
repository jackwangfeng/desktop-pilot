// Run each variant in a fresh test-only .app. Record actual button callbacks.
import AppKit
let app = NSApplication.shared
let variant = CommandLine.arguments[1]
let w = NSWindow(contentRect: NSRect(x:160,y:180,width:480,height:240),
                 styleMask:[.titled,.closable],backing:.buffered,defer:false)
w.title = "DPReceiptFixture"
let label = NSTextField(labelWithString:"Before")
label.frame = NSRect(x:30,y:160,width:240,height:30)
w.contentView!.addSubview(label)
final class Controller: NSObject {
    func add(_ name:String, _ x:Int, _ trap:Bool) {
        let b=NSButton(title:name,target:self,action:trap ? #selector(wrong) : #selector(tap(_:)))
        b.frame=NSRect(x:x,y:50,width:160,height:36)
        w.contentView!.addSubview(b)
    }
    @objc func wrong() { print("trap"); fflush(stdout) }
    @objc func tap(_ b:NSButton) {
        print("tap"); fflush(stdout)
        if label.stringValue != "Before" {label.stringValue="Done";return}
        label.stringValue="After"
        switch variant {
        case "move":
            b.setFrameOrigin(NSPoint(x:285,y:50))
            add("Trap",30,true)
        case "duplicate": add("Next",285,true)
        case "disabled": b.isEnabled=false
        case "labelTwin":
            let other=NSTextField(labelWithString:"After")
            other.frame=NSRect(x:30,y:120,width:240,height:30)
            w.contentView!.addSubview(other)
        case "replaceLabel":
            let other=NSTextField(labelWithString:"After")
            other.frame=label.frame
            label.removeFromSuperview()
            w.contentView!.addSubview(other)
        case "stable":break
        default: fatalError("invalid variant")
        }
    }
}
let controller=Controller()
controller.add("Next",30,false)
app.setActivationPolicy(.regular)
w.makeKeyAndOrderFront(nil)
app.activate(ignoringOtherApps:true)
app.run()
