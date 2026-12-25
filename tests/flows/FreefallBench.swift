// Install as the benchmark copy's freefall-client/main.swift. No changes to the libraries.
import AppKit
import FreefallClient
import FreefallCore

guard CommandLine.arguments.count == 2, let pid = Int32(CommandLine.arguments[1]),
      let app = NSRunningApplication(processIdentifier: pid),
      app.bundleIdentifier == "ai.freefall.fixture",
      app.bundleURL?.standardizedFileURL.path == URL(fileURLWithPath: "mini71742/FixtureApp.app").standardizedFileURL.path,
      AXIsProcessTrusted() else { exit(2) }
let executor = Executor(mode: .background, targetApp: "FixtureApp")
let mapping = Displays.mapping(for: Displays.main)
print("READY")
fflush(stdout)
while let line = readLine() {
    guard NSWorkspace.shared.frontmostApplication?.processIdentifier == pid,
          let parts = try? JSONDecoder().decode([String].self, from: Data(line.utf8)),
          (1...2).contains(parts.count) else { exit(3) }
    let (entries, truncated) = ElementReader.table(of: app, mapping: mapping)
    let matches = entries.filter { e in
        let i = e.info
        return i.id == (parts.count == 1 ? "button-" + parts[0] : parts[0] + "-field")
    }
    guard !truncated, matches.count == 1, let e = matches.first, let n = e.info.n else {
        print("MISSING")
        fflush(stdout)
        continue
    }
    var command = "press #\(n)"
    if parts.count == 2 {
        let quoted = try JSONEncoder().encode(parts[1])
        command = "type #\(n) " + String(decoding: quoted, as: UTF8.self)
    }
    guard let parsed = CommandParser.parse(command)?.command, parsed.element == n,
          NSWorkspace.shared.frontmostApplication?.processIdentifier == pid else { exit(4) }
    let out = executor.executeElement(parsed, node: e.ref, expected: e.snapshot, mapping: mapping)
    print(out.ok ? "OK" : "FAIL")
    fflush(stdout)
}
executor.releaseAll()
