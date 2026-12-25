// Only report boolean toolbar state in a known test application.
import AppKit
func read(_ node:AXUIElement,_ key:String)->AnyObject? {
    var v:CFTypeRef?
    guard AXUIElementCopyAttributeValue(node,key as CFString,&v) == .success else {return nil}
    return v
}
guard CommandLine.arguments.count == 3, let pid=Int32(CommandLine.arguments[1]),
      let app=NSRunningApplication(processIdentifier:pid),app.bundleIdentifier==CommandLine.arguments[2],
      ["com.apple.ActivityMonitor","com.apple.clock","com.apple.ColorSyncUtility","com.apple.FontBook"].contains(app.bundleIdentifier),
      AXIsProcessTrusted() else {exit(2)}
let ax=AXUIElementCreateApplication(pid)
guard let w=read(ax,"AXFocusedWindow") else {exit(3)}
func value(_ name:String)->Bool {
    guard !app.isTerminated, NSWorkspace.shared.frontmostApplication?.processIdentifier==pid,
          let window=read(ax,"AXFocusedWindow"),CFEqual(w,window),
          let all=read(window as! AXUIElement,"AXChildren") as? [AXUIElement] else{return false}
    let bars=all.filter{read($0,"AXRole") as? String=="AXToolbar"}
    guard bars.count==1 else{return false}
    let selected=read(bars[0],"AXSelectedChildren") as? [AXUIElement] ?? []
    var found=0
    func walk(_ n:AXUIElement,_ depth:Int) {
        guard depth<6 else {return}
        let role=read(n,"AXRole") as? String
        if role=="AXRadioButton" || role=="AXButton" {
            guard let owner=read(n,"AXWindow"),CFEqual(owner,w),
                  read(n,"AXTitle") as? String==name || read(n,"AXDescription") as? String==name else {return}
            if read(n,"AXValue") as? Bool == true || selected.contains(where:{CFEqual($0,n)}) {found+=1}
        } else if let children=read(n,"AXChildren") as? [AXUIElement],children.count<=64 {
            for c in children {walk(c,depth+1)}
        }
    }
    walk(bars[0],0)
    return found==1
}
print("READY");fflush(stdout)
while let name=readLine(){print(value(name) ? "YES":"NO");fflush(stdout)}
