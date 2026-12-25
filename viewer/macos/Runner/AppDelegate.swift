import Cocoa
import FlutterMacOS

// LaunchServices starts a separate, background-only instance for a local
// Chrome task. Never initialize Flutter or another sharing listener here.
@main
enum DesktopPilotEntry {
  static func main() {
    let args = Array(CommandLine.arguments.dropFirst())
    guard args.first == "--pilot-web" else {
      exit(NSApplicationMain(CommandLine.argc, CommandLine.unsafeArgv))
    }
    let command = Array(args.dropFirst())
    let allowed = command == ["list_windows"] || command == ["native-pool","session"] ||
      command == ["native-pool","--write","session"] || (
      (command.count == 3 || command.count == 4) &&
      (command[0] == "web" || (["auto","web-only"].contains(command[0]) && command.last == "session")) && (UInt32(command[1]) ?? 0) > 0 &&
      (command.count == 3 || command[2] == "--write") &&
      ["session","script"].contains(command.last ?? ""))
    guard allowed, let executable = Bundle.main.executableURL else { exit(64) }
    let worker = Process()
    worker.executableURL = executable.deletingLastPathComponent().appendingPathComponent("pilot-cli")
    worker.arguments = ["--local"] + command
    if command.first == "auto" || command.first == "native-pool" {
      var environment = ProcessInfo.processInfo.environment
      environment["PILOT_LOCAL_AX_ONLY"] = "1"
      environment["PILOT_AX_TRANSITIONS"] = "1"
      for key in ["PILOT_AX_BACKGROUND","PILOT_FORM_STAGES","PILOT_AX_BUTTON_BUNDLE","PILOT_AX_FAST_BUTTONS"] {
        environment.removeValue(forKey: key)
      }
      worker.environment = environment
    }
    worker.standardInput = FileHandle.standardInput
    worker.standardOutput = FileHandle.standardOutput
    do {
      print("pilot-web-ready")
      fflush(stdout)
      try worker.run()
      worker.waitUntilExit()
      exit(worker.terminationStatus)
    } catch { exit(70) }
  }
}

class AppDelegate: FlutterAppDelegate {
  override func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
    return false
  }

  override func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
    guard let window = mainFlutterWindow as? MinimizingWindow else { return true }
    window.restoreFromDock()
    return false
  }

  override func applicationSupportsSecureRestorableState(_ app: NSApplication) -> Bool {
    return true
  }
}
