import AppKit

// Test-only fixture. Every launch starts a fresh workflow and event log.
let env = ProcessInfo.processInfo.environment
let kind = env["FLOW_KIND"]!
let path = env["FLOW_LOG"]!
let shifted = env["FLOW_SHIFT"] == "1"
// Wizard only: "move" flips sides each step and leaves a Trap behind; "delay" also reveals the next button late.
let variant = kind == "Wizard" && env["FLOW_SPEC"] == nil ? (env["FLOW_WIZARD_VARIANT"] ?? "") : ""
guard ["", "move", "delay"].contains(variant) else { fatalError("unknown FLOW_WIZARD_VARIANT: \(variant)") }
let app = NSApplication.shared
let window = NSWindow(contentRect: NSRect(x: 120, y: 160, width: 540, height: 360),
                      styleMask: [.titled, .closable], backing: .buffered, defer: false)
let flowView = window.contentView!
let extra = env["FLOW_SPEC"].flatMap { try? JSONDecoder().decode([String:[String]].self, from:Data($0.utf8)) }
let fields = extra?["fields"] ?? (kind == "Triple" ? ["City Search", "Team Search", "Item Search"] :
    kind == "Form" ? ["City", "Team"] :
    kind == "Pair" ? ["City Search", "Team Search"] : ["Search"])
let actions = extra?["actions"] ?? (["Steps", "Wizard"].contains(kind) ? ["Search", "Details", "Preview", "Finish"] :
    (["Pair", "Form", "Triple"].contains(kind) ? ["Apply"] : ["Search"]))
var inputs = [NSTextField]()
var history = [String]()
var rows = ""
let status = NSTextField(labelWithString: "Ready")

final class Flow: NSObject {
    func stage() {
        flowView.subviews.filter { $0 is NSButton }.forEach { $0.removeFromSuperview() }
        if history.count >= actions.count {
            status.stringValue = "Completed"
            return
        }
        let title = actions[history.count]
        if kind == "Wizard" {
            status.stringValue = "Step \(history.count + 1) of 4. Next: \(title)"
        }
        let button = NSButton(title: title, target: self, action: #selector(press(_:)))
        let flipped = !variant.isEmpty && history.count % 2 == 1
        button.frame = NSRect(x: shifted != flipped ? 300 : 25, y: fields.count >= 3 ? 85 : 110, width: 175, height: 40)
        button.setAccessibilityIdentifier("button-" + title)
        if !variant.isEmpty && !history.isEmpty {
            // The Trap sits exactly where the previous step's button was.
            let trap = NSButton(title: "Trap", target: self, action: #selector(trapped(_:)))
            trap.frame = button.frame
            trap.frame.origin.x = shifted != flipped ? 25 : 300
            trap.setAccessibilityIdentifier("button-Trap")
            flowView.addSubview(trap)
        }
        if variant == "delay" && !history.isEmpty {
            perform(#selector(reveal(_:)), with: button, afterDelay: 0.08, inModes: [.common])
        } else {
            flowView.addSubview(button)
        }
        if extra != nil {
            let reset = NSButton(title:"Reset", target:self, action:#selector(press(_:)))
            reset.frame = NSRect(x: shifted ? 25 : 300, y:button.frame.origin.y,width:175,height:40)
            flowView.addSubview(reset)
        }
    }
    @objc func reveal(_ button: NSButton) {
        flowView.addSubview(button)
    }
    // A Trap press is logged but never advances the wizard.
    @objc func trapped(_ sender: NSButton) {
        record(sender.title)
    }
    @objc func press(_ sender: NSButton) {
        history.append(sender.title)
        record(sender.title)
        stage()
    }
    func record(_ title: String) {
        let now = ProcessInfo.processInfo.systemUptime
        let values = inputs.map { $0.stringValue }.joined(separator: "|")
        rows += "\(now) \(title) \(values)\n"
        try! rows.write(toFile: path, atomically: true, encoding: .utf8)
    }
}
if extra != nil {
    let label = NSTextField(labelWithString:"Workspace")
    label.frame = NSRect(x:25,y:315,width:300,height:25)
    flowView.addSubview(label)
}
let flow = Flow()
window.title = "FixtureApp"
for (i, name) in fields.enumerated() {
    let y = 275 - 65 * (shifted ? fields.count - 1 - i : i)
    let label = NSTextField(labelWithString: name)
    label.frame = NSRect(x: 20, y: y, width: 125, height: 28)
    let input = NSTextField(frame: NSRect(x: shifted ? 215 : 155, y: y, width: 270, height: 30))
    input.placeholderString = name
    input.setAccessibilityLabel(name)
    input.setAccessibilityIdentifier(name + "-field")
    flowView.addSubview(label)
    flowView.addSubview(input)
    inputs.append(input)
}
status.frame = NSRect(x: 25, y: 40, width: 400, height: 30)
status.setAccessibilityIdentifier("result-label")
flowView.addSubview(status)
flow.stage()
let positions = inputs.map { [Int($0.frame.origin.x), Int($0.frame.origin.y)] }
let geometry = try! JSONSerialization.data(withJSONObject: positions)
try! geometry.write(to: URL(fileURLWithPath: path + ".positions"))
// Recovery test only. Let the application change a value between two
// processes while keeping its original PID, window and control identities.
if env["FLOW_RECOVERY_TEST"] == "1" {
    _ = Timer.scheduledTimer(withTimeInterval: 0.02, repeats: true) { timer in
        guard FileManager.default.fileExists(atPath: path + ".edit") else { return }
        timer.invalidate()
        window.makeFirstResponder(nil)
        inputs[0].stringValue = "Changed by application"
        flow.record("Edited")
    }
}
window.makeKeyAndOrderFront(nil)
app.run()
