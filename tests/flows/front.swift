import AppKit
let front = NSWorkspace.shared.frontmostApplication
if CommandLine.arguments.count == 3 {
  // Only move one pixel while the private fixture is frontmost.
  guard front?.processIdentifier == Int32(CommandLine.arguments[2]),
    let p = CGEvent(source: nil)?.location else { exit(2) }
  CGEvent(mouseEventSource: nil, mouseType: .mouseMoved,
    mouseCursorPosition: CGPoint(x:p.x+1, y:p.y), mouseButton:.left)?.post(tap:.cghidEventTap)
} else { print(front?.bundleIdentifier ?? "") }
