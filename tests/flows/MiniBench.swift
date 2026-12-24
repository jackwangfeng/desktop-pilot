// Build alongside the upstream MiniSkydiveKit sources. Only the isolated
// FixtureApp may receive events, even if focus changes during a run.
import AppKit

@main struct MiniBench {
    @MainActor static func main() async {
        guard CommandLine.arguments.count == 2,
              let pid = Int32(CommandLine.arguments[1]),
              let fixture = NSRunningApplication(processIdentifier: pid),
              fixture.bundleIdentifier == "ai.freefall.fixture",
              fixture.bundleURL?.standardizedFileURL.path ==
                URL(fileURLWithPath: "mini71742/FixtureApp.app").standardizedFileURL.path,
              AXIsProcessTrusted() else { exit(2) }
        let executor = QuartzActionExecutor()
        let display = CGMainDisplayID()
        let box = CGDisplayBounds(display)
        let system = AXUIElementCreateSystemWide()
        print("READY")
        fflush(stdout)
        while let line = readLine() {
            guard NSWorkspace.shared.frontmostApplication?.processIdentifier == pid,
                  let action = QuartzActionExecutor.parse(line: line) else { exit(3) }
            var element: AXUIElement?
            var owner: pid_t = 0
            switch action {
            case let .click(x, y, _, _):
                guard box.contains(CGPoint(x: x, y: y)),
                      AXUIElementCopyElementAtPosition(system, Float(x), Float(y), &element) == .success,
                      let element, AXUIElementGetPid(element, &owner) == .success, owner == pid
                else { exit(4) }
            case .typeText:
                // A newly opened AppKit form can have a first responder
                // before the system-wide AX focused element is published.
                let app = AXUIElementCreateApplication(pid)
                var focused: CFTypeRef?
                guard AXUIElementCopyAttributeValue(app, kAXFocusedWindowAttribute as CFString, &focused) == .success,
                      let focused, AXUIElementGetPid(focused as! AXUIElement, &owner) == .success, owner == pid,
                      NSWorkspace.shared.frontmostApplication?.processIdentifier == pid
                else { exit(5) }
            default: exit(6)
            }
            let cmd = IncomingCommand(cmdId: "bench", line: line, frameSeq: 1, mode: "drive", displayId: nil)
            let result = await executor.execute(command: cmd, frameSize: box.size, displayId: display)
            guard result.ok else { exit(7) }
            print("OK")
            fflush(stdout)
        }
    }
}
