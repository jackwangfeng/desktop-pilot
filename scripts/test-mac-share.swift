// Run with bash scripts/test-mac-share.sh /path/to/libpilot_host.dylib
// Uses only the built-in test window and its private local socket.
import AppKit

func check(_ pass: Bool, _ reason: String) {
  if !pass { fputs("FAIL: " + reason + "\n", stderr); exit(1) }
}
func settle(_ seconds: Double = 0.45) {
  RunLoop.current.run(until: Date().addingTimeInterval(seconds))
}

let app = NSApplication.shared
app.setActivationPolicy(.accessory)
app.finishLaunching()
let mainWindow = MinimizingWindow(contentRect: NSRect(x: 100, y: 90, width: 800, height: 632),
  styleMask: [.titled, .closable, .miniaturizable, .resizable], backing: .buffered, defer: false)
mainWindow.configureCloseButton()
mainWindow.identifier = NSUserInterfaceItemIdentifier("DesktopPilotMain")
mainWindow.title = "DesktopPilot · 共享对话框测试"
mainWindow.makeKeyAndOrderFront(nil)
let socketFile = NSHomeDirectory() + "/Library/Caches/DesktopPilot-Rust-demo.socket"
check(!FileManager.default.fileExists(atPath: socketFile), "existing demo in use")
guard let lib = dlopen(CommandLine.arguments[1], RTLD_NOW) else {
  fputs(String(cString: dlerror()), stderr)
  exit(1)
}
let show = unsafeBitCast(dlsym(lib, "pilot_show_share"), to: (@convention(c) () -> Void).self)
let stop = unsafeBitCast(dlsym(lib, "pilot_stop_share"), to: (@convention(c) () -> Void).self)
let active = unsafeBitCast(dlsym(lib, "pilot_share_active"), to: (@convention(c) () -> Int32).self)
func click(_ title: String) {
  if title == "开始共享" {
    // Always choose the built-in target, even if a display is preselected.
    guard let picker = mainWindow.attachedSheet?.contentView?.subviews.compactMap({ $0 as? NSPopUpButton }).first(where: { $0.itemTitles.first == "内置测试窗口" }) else { exit(1) }
    picker.selectItem(at: 0)
    picker.sendAction(picker.action, to: picker.target)
  }
  let buttons = mainWindow.attachedSheet?.contentView?.subviews.compactMap { $0 as? NSButton }
  guard let button = buttons?.first(where: { $0.title == title }) else {
    check(false, "missing button " + title)
    return
  }
  button.performClick(nil)
  settle()
}
func readFrame() throws {
  let path = try String(contentsOfFile: socketFile, encoding: .utf8).trimmingCharacters(in: .newlines)
  let task = Process()
  task.executableURL = URL(fileURLWithPath: "/usr/bin/python3")
  task.arguments = ["-c", """
import json, socket, sys
s=socket.socket(socket.AF_UNIX)
s.settimeout(4)
s.connect(sys.argv[1])
s.sendall(b'{"op":"live","base":0}\\n')
r=json.loads(s.makefile('rb').readline())
assert r.get('ok'), r.get('error')
print('live frame received', sorted(r.keys()))
""", path]
  try task.run()
  while task.isRunning { settle(0.03) }
  check(task.terminationStatus == 0, "no frame")
}
show()
show()
settle()
check(mainWindow.sheets.count == 1 && mainWindow.attachedSheet?.sheetParent === mainWindow, "not a sheet")
click("关闭")
check(mainWindow.attachedSheet == nil && active() == 0, "cancel started sharing")
show()
settle()
click("开始共享")
check(active() == 1, "start")
try readFrame()
click("关闭并继续共享")
check(mainWindow.attachedSheet == nil && active() == 1, "dismiss stopped sharing")
try readFrame()
mainWindow.miniaturize(nil)
settle(0.8)
check(mainWindow.isMiniaturized && active() == 1, "minimize stopped sharing")
try readFrame()
mainWindow.deminiaturize(nil)
settle(0.8)
check(!mainWindow.isMiniaturized && active() == 1, "restore stopped sharing")
try readFrame()
mainWindow.standardWindowButton(.closeButton)?.performClick(nil)
settle(0.8)
check(mainWindow.isMiniaturized && active() == 1, "red close button stopped sharing")
try readFrame()
mainWindow.restoreFromDock()
settle(0.8)
check(mainWindow.isVisible && !mainWindow.isMiniaturized, "Dock reopen failed")
mainWindow.performClose(nil)
settle(0.8)
check(mainWindow.isMiniaturized && active() == 1, "Cmd-W stopped sharing")
mainWindow.restoreFromDock()
settle(0.8)
try readFrame()
show()
settle()
mainWindow.attachedSheet?.cancelOperation(nil)
settle()
check(mainWindow.attachedSheet == nil && active() == 1, "escape stopped sharing")
try readFrame()
show()
settle()
click("停止共享")
check(active() == 0, "stop button")
click("开始共享")
click("关闭并继续共享")
stop()
settle()
check(active() == 0 && !FileManager.default.fileExists(atPath: socketFile), "main window stop")
print("PASS: share dialog lifecycle")
