// Local lab only. Isolated documents and the foreground Calculator.
import AppKit
import FreefallClient
import FreefallCore

let args = CommandLine.arguments
let allowed = ["com.apple.TextEdit","com.apple.Preview","com.apple.calculator",
               "com.apple.ScriptEditor2","com.apple.finder"]
guard args.count == 3, let pid = Int32(args[1]), let app = NSRunningApplication(processIdentifier:pid),
      let bundle = app.bundleIdentifier, allowed.contains(bundle), AXIsProcessTrusted() else {exit(2)}
let root = AXUIElementCreateApplication(pid)
func valid() -> Bool {
    var v: CFTypeRef?
    guard NSWorkspace.shared.frontmostApplication?.processIdentifier == pid,
          AXUIElementCopyAttributeValue(root,"AXFocusedWindow" as CFString,&v) == .success, let v else {return false}
    if bundle == "com.apple.calculator" {return true}
    var title: CFTypeRef?
    return AXUIElementCopyAttributeValue(v as! AXUIElement,"AXTitle" as CFString,&title) == .success
        && (title as? String)?.contains("DPBench103") == true
}
guard valid() else {exit(3)}
let mapping = Displays.mapping(for: Displays.main)
let executor = Executor(mode: .background, targetApp:app.localizedName ?? "")
print("READY")
fflush(stdout)
while let line=readLine() {
    guard valid(), let p = try? JSONDecoder().decode([String].self,from:Data(line.utf8)) else {exit(4)}
    let (entries, cut) = ElementReader.table(of:app,mapping:mapping)
    var result = "MISSING"
    if args[2]=="write", (2...3).contains(p.count), !p[1].isEmpty {
        let labels = ["com.apple.TextEdit":["First Text View"],"com.apple.ScriptEditor2":["描述","结果","日志"],
                      "com.apple.Preview":["高亮标记"], "com.apple.finder":["列表视图","分栏视图","图标视图"],
                      "com.apple.calculator":["1","2","3","4","5","6","7","8","9","删除"]]
        guard labels[bundle]?.contains(p[1]) == true,
              let window = AXNode(root).attr("AXFocusedWindow") else {exit(8)}
        let matches=entries.filter { e in
            let n=e.ref
            guard n.role==p[0], let owner=n.attr("AXWindow"), CFEqual(owner,window) else {return false}
            return [n.title,n.label,n.string("AXPlaceholderValue") ?? "",n.identifier].contains(p[1])
        }
        if !cut, matches.count == 1, let e=matches.first, let number=e.info.n {
            var cmd="press #\(number)"
            if p.count == 3 {
                guard ["AXTextField","AXTextArea"].contains(p[0]),p[2].hasPrefix("Bench") else {exit(5)}
                cmd="type #\(number) "+String(decoding:try! JSONEncoder().encode(p[2]),as:UTF8.self)
            } else if !["AXButton","AXRadioButton"].contains(p[0]) {exit(6)}
            guard let parsed=CommandParser.parse(cmd)?.command,parsed.element==number, valid() else {exit(7)}
            result=executor.executeElement(parsed,node:e.ref,expected:e.snapshot,mapping:mapping).ok ? "OK":"FAIL"
        }
    }
    print(result)
    fflush(stdout)
}
executor.releaseAll()
