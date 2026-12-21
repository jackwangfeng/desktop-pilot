import CoreGraphics
import Darwin
import Foundation

/// The Rust call is synchronous. Borrow one image and keep every returned C
/// string alive until the call finishes, including retried hardware formats.
private final class VideoContext {
  var image: CGImage?
  var stream: HardwareVideo?
  private var outputs: [UnsafeMutablePointer<CChar>] = []

  func finish() {
    image = nil
    for output in outputs { free(output) }
    outputs.removeAll(keepingCapacity: true)
  }

  func encode(codec: UInt32, first: UInt32) -> UnsafePointer<CChar>? {
    guard let image, codec == 1 || codec == 2 else { return nil }
    do {
      if first != 0 {
        stream = nil
        stream = try HardwareVideo(
          width: image.width, height: image.height,
          codec: codec == 1 ? "h264" : "hevc")
      }
      guard let stream, let output = strdup(try stream.encode(image).base64EncodedString())
      else { return nil }
      outputs.append(output)
      return UnsafePointer(output)
    } catch {
      stream = nil
      return nil
    }
  }
}

private func encodeVideo(_ ctx: UnsafeMutableRawPointer?, _ codec: UInt32, _ first: UInt32)
  -> UnsafePointer<CChar>?
{
  guard let ctx else { return nil }
  return Unmanaged<VideoContext>.fromOpaque(ctx).takeUnretainedValue()
    .encode(codec: codec, first: first)
}

/// One Rust state machine per ordered session. Swift owns native image and video I/O.
final class PilotCore {
  private enum Failure: Error { case invalidSize, render, invalidResponse }
  private let handle: UnsafeMutableRawPointer?
  private let video = VideoContext()

  init(write: Bool) { handle = dp_new(write ? 1 : 0) }
  deinit { if let handle { dp_free(handle) } }

  func reset() {
    if let handle { dp_reset(handle) }
    video.stream = nil
  }

  func process(_ image: CGImage, _ payload: [String: Any]) throws -> [String: Any] {
    guard let handle else { throw Failure.invalidResponse }
    var input = payload
    input["width"] = image.width
    input["height"] = image.height
    let json = try JSONSerialization.data(withJSONObject: input)
    let bytes = try Self.rgb(image)
    video.image = image
    defer { video.finish() }
    let result = String(decoding: json, as: UTF8.self).withCString { text in
      bytes.withUnsafeBufferPointer { buffer in
        dp_process(
          handle, text, buffer.baseAddress, buffer.count,
          Unmanaged.passUnretained(video).toOpaque(), encodeVideo)
      }
    }
    guard let result else { throw Failure.invalidResponse }
    defer { dp_release(result) }
    let data = Data(bytes: result, count: strlen(result))
    guard let reply = try JSONSerialization.jsonObject(with: data) as? [String: Any],
      reply["ok"] is Bool
    else { throw Failure.invalidResponse }
    if let packet = reply["video"] as? [String: Any],
      let kind = packet["kind"] as? String, kind != "hevc" && kind != "h264"
    {
      video.stream = nil
    }
    return reply
  }

  private static let color = CGColorSpace(name: CGColorSpace.sRGB)!

  /// Flatten the source over black in sRGB. Both PNG and digest use these exact bytes.
  private static func rgb(_ image: CGImage) throws -> [UInt8] {
    let w = image.width
    let h = image.height
    guard w > 0, h > 0, w <= 2560, h <= 1600 else { throw Failure.invalidSize }
    let flags = CGImageAlphaInfo.noneSkipLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue
    guard
      let ctx = CGContext(
        data: nil, width: w, height: h, bitsPerComponent: 8,
        bytesPerRow: w * 4, space: color, bitmapInfo: flags),
      let data = ctx.data
    else { throw Failure.render }
    ctx.setFillColor(red: 0, green: 0, blue: 0, alpha: 1)
    ctx.fill(CGRect(x: 0, y: 0, width: w, height: h))
    ctx.draw(image, in: CGRect(x: 0, y: 0, width: w, height: h))
    let pixels = data.assumingMemoryBound(to: UInt8.self)
    var bytes = [UInt8](repeating: 0, count: w * h * 3)
    for i in 0..<(w * h) {
      bytes[i * 3] = pixels[i * 4]
      bytes[i * 3 + 1] = pixels[i * 4 + 1]
      bytes[i * 3 + 2] = pixels[i * 4 + 2]
    }
    return bytes
  }
}
