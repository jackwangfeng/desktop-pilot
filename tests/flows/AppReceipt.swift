// Test-only, read-only AX checker. Never emit document contents.
import AppKit
func read(_ n:AXUIElement,_ k:String)->AnyObject? {
    var v: CFTypeRef?
    guard AXUIElementCopyAttributeValue(n,k as CFString,&v) == .success else {return nil}
    return v
}
func text(_ n:AXUIElement,_ k:String)->String { read(n,k) as? String ?? "" }
let args=CommandLine.arguments
guard args.count==3, let pid=Int32(args[1]), let bundle=NSRunningApplication(processIdentifier:pid)?.bundleIdentifier,
      ["com.apple.TextEdit","com.apple.Preview","com.apple.ScriptEditor2","com.apple.finder","com.apple.calculator"].contains(bundle),
      AXIsProcessTrusted() else {exit(2)}
let app=AXUIElementCreateApplication(pid)
func focused()->AXUIElement? {
    guard NSWorkspace.shared.frontmostApplication?.processIdentifier==pid,
          let v=read(app,"AXFocusedWindow"), CFGetTypeID(v)==AXUIElementGetTypeID() else {return nil}
    let w=v as! AXUIElement
    let title=text(w,"AXTitle")
    guard (args[2].contains("DPBench103") || bundle=="com.apple.calculator"),
        title==args[2] || (bundle=="com.apple.Preview" && title.hasPrefix(args[2]+" – ")) else {return nil}
    return w
}
guard let window=focused() else {exit(3)}
var budget=0
var nodes=[String:AXUIElement]()
func collect(_ n:AXUIElement,_ depth:Int) {
    budget+=1
    if budget>600 || depth>20 {return}
    let role=text(n,"AXRole")
    if role=="AXRadioButton" {nodes[text(n,"AXDescription")]=n}
    if role=="AXTextArea" {nodes[text(n,"AXIdentifier")]=n}
    if role=="AXStaticText" && bundle=="com.apple.calculator" {nodes["display"]=n}
    if ["AXTextArea","AXTextField","AXTable","AXOutline","AXSecureTextField","AXWebArea","AXBrowser"].contains(role){return}
    for child in read(n,"AXChildren") as? [AXUIElement] ?? [] {collect(child,depth+1)}
}
func verify(_ key:String,_ expected:String)->Bool {
    guard let node=nodes[key], let owner=read(node,"AXWindow"), CFEqual(owner,window),
          let v=read(node,"AXValue") else {return false}
    if key=="display" || key=="First Text View" {
        guard let value=v as? String else {return false}
        return value.replacingOccurrences(of:"\u{200e}",with:"")==expected
    }
    return (v as? Bool).map { ($0 ? "1":"0")==expected } ?? false
}
collect(window,0)
print("READY");fflush(stdout)
while let line=readLine() {
    guard let p=try? JSONDecoder().decode([String].self,from:Data(line.utf8)),p.count==2,
          let current=focused(),CFEqual(current,window) else {exit(4)}
    if !verify(p[0],p[1]) {
        nodes.removeAll();budget=0;collect(window,0)
    }
    if p[0]=="display" && p[1]=="read_test_digit",bundle=="com.apple.calculator",
       let node=nodes[p[0]], let owner=read(node,"AXWindow"),CFEqual(owner,window) {
        let digit=text(node,"AXValue").replacingOccurrences(of:"\u{200e}",with:"")
        guard (1...3).contains(digit.count),digit.allSatisfy({"123456789".contains($0)}) else {exit(7)}
        print(digit)
    } else {
        print(verify(p[0],p[1]) ? "YES":"NO")
    }
    fflush(stdout)
}
