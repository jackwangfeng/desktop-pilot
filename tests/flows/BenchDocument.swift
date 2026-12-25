// Test setup/teardown only. Never close a window with an unrelated document.
import AppKit
func read(_ n:AXUIElement,_ k:String)->AnyObject? {
    var v:CFTypeRef?
    AXUIElementCopyAttributeValue(n,k as CFString,&v)
    return v
}
func menu(_ n:AXUIElement, _ depth:Int)->AXUIElement? {
    guard depth<5 else {return nil}
    if read(n,"AXMenuItemCmdChar") as? String=="S",
       read(n,"AXMenuItemCmdModifiers") as? Int==0,read(n,"AXTitle") as? String=="保存" {return n}
    for c in read(n,"AXChildren") as? [AXUIElement] ?? [] {
        if let found=menu(c,depth+1) {return found}
    }
    return nil
}
let args=CommandLine.arguments
guard args.count==3, args[1].hasPrefix("DPBench103-"),args[1].hasSuffix(".txt"),
      !args[1].contains("/"),args[2].hasPrefix("Bench"),
      let app=NSWorkspace.shared.frontmostApplication,app.bundleIdentifier=="com.apple.TextEdit"
else {exit(2)}
let url=URL(fileURLWithPath:FileManager.default.currentDirectoryPath).appendingPathComponent(args[1])
let a=AXUIElementCreateApplication(app.processIdentifier)
func current()->AXUIElement? {
    guard NSWorkspace.shared.frontmostApplication?.processIdentifier==app.processIdentifier,
          let v=read(a,"AXFocusedWindow") else {return nil}
    let w=v as! AXUIElement
    guard read(w,"AXTitle") as? String == args[1],let path=read(w,"AXDocument") as? String,
          URL(string:path)?.standardizedFileURL.path==url.standardizedFileURL.path else {return nil}
    return w
}
guard let initial=current() else {exit(3)}
func saved()->Bool { (try? Data(contentsOf:url))==Data(args[2].utf8) }
if !saved() {
    guard let bar=read(a,"AXMenuBar"),let save=menu(bar as! AXUIElement,0),
          let w=current(),CFEqual(w,initial),
          AXUIElementPerformAction(save,"AXPress" as CFString) == .success else {exit(4)}
    for _ in 0..<60 {if saved(){break};Thread.sleep(forTimeInterval:0.02)}
}
guard saved(),let w=current(),CFEqual(w,initial),let button=read(w,"AXCloseButton"),
      AXUIElementPerformAction(button as! AXUIElement,"AXPress" as CFString) == .success else {exit(5)}
print("saved")
