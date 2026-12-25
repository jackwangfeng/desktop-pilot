// Test only. No free-form commands, coordinates, text entry or destructive controls.
import AppKit
import FreefallClient
import FreefallCore

let permitted = ["com.apple.ActivityMonitor":["CPU","内存"],
                 "com.apple.clock":["世界时钟","秒表"],
                 "com.apple.FontBook":["网格视图","列表视图"],
                 "com.apple.ColorSyncUtility":["描述文件急救","计算器"]]
guard CommandLine.arguments.count == 2, let pid = Int32(CommandLine.arguments[1]),
      let app = NSRunningApplication(processIdentifier:pid), let bundle = app.bundleIdentifier,
      let names = permitted[bundle], AXIsProcessTrusted() else {exit(2)}
let root = AXNode(AXUIElementCreateApplication(pid))
guard let window = root.attr("AXFocusedWindow") else {exit(3)}
func valid() -> Bool {
    guard !app.isTerminated, NSWorkspace.shared.frontmostApplication?.processIdentifier == pid,
          let current = root.attr("AXFocusedWindow") else {return false}
    return CFEqual(current,window)
}
let mapping = Displays.mapping(for: Displays.main)
let executor = Executor(mode:.background,targetApp:app.localizedName ?? "")
print("READY");fflush(stdout)
while let name = readLine() {
    guard valid(), names.contains(name) else {exit(4)}
    let (entries, cut) = ElementReader.table(of:app,mapping:mapping)
    let matches = entries.filter { entry in
        let n = entry.ref
        guard n.role == (bundle=="com.apple.ColorSyncUtility" ? "AXButton":"AXRadioButton"),
              let owner = n.attr("AXWindow"), CFEqual(owner,window) else {return false}
        return [n.title,n.label].contains(name)
    }
    var result = cut ? "CUT" : (matches.count == 1 ? "INVALID" : "MATCHES_\(matches.count)")
    if !cut, matches.count == 1, let e = matches.first, let number=e.info.n,
       let parsed=CommandParser.parse("press #\(number)")?.command, parsed.element==number, valid() {
        result=executor.executeElement(parsed,node:e.ref,expected:e.snapshot,mapping:mapping).ok ? "OK":"FAIL"
    }
    print(result);fflush(stdout)
}
executor.releaseAll()
