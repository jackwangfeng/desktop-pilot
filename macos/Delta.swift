import CoreGraphics
import Foundation

/// Standalone benchmark adapter using the same Rust encoder as LiveSession.
final class Delta {
  private enum Failure: Error { case encodingFailed }
  private let core = PilotCore(write: false)

  func encode(_ image: CGImage, base: Int?, codecs: [String] = []) throws -> [String: Any] {
    var request: [String: Any] = ["op": "encode", "codecs": codecs]
    request["base"] = base.map { $0 as Any } ?? NSNull()
    do {
      let reply = try core.process(image, ["request": request])
      guard reply["ok"] as? Bool == true, let packet = reply["video"] as? [String: Any]
      else { throw Failure.encodingFailed }
      return packet
    } catch {
      core.reset()
      throw error
    }
  }
}
