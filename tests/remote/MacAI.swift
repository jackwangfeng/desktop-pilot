// Isolated AppKit ticket test. Only stdout's private pipe gets the invitation.
import AppKit

@main struct MacAI {
  @MainActor static func main() async throws {
    guard CommandLine.arguments.count == 2 else { throw PilotError.stopped }
    _ = NSApplication.shared
    let folder = "/tmp/" + "Pilot-" + UUID().uuidString
    guard mkdir(folder, 0o700) == 0 else { throw PilotError.stopped }
    defer { rmdir(folder) }
    let demo = Demo()
    let window = NSWindow(contentRect: demo.view.bounds, styleMask: .borderless,
                          backing: .buffered, defer: false)
    window.contentView = demo.view
    window.alphaValue = 0
    window.orderBack(nil)
    defer { window.orderOut(nil) }
    let session = LiveSession(demo, write: true)
    let path = folder + "/s"
    let server = try LocalSocket(path: path, onDisconnect: { session.disconnect() }) {
      await session.dispatch($0)
    }
    defer { server.stop() }
    guard let hub = dp_direct_start_ai(path, CommandLine.arguments[1], 1) else {
      throw PilotError.stopped
    }
    defer { dp_direct_stop(hub) }
    guard let url = dp_direct_uri(hub) else { throw PilotError.stopped }
    print(String(cString: url))
    fflush(stdout)
    dp_release(url)
    for _ in 0..<300 {
      try await Task.sleep(nanoseconds: 100_000_000)
      if demo.status.stringValue == "Verified" {
        try await Task.sleep(nanoseconds: 700_000_000)
        print("receipt")
        return
      }
    }
    throw PilotError.stopped
  }
}
