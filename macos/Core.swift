import CoreGraphics
import Accelerate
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
  // DesktopTarget reuses the exact immutable image between SCStream samples.
  // A weak reference must not hold a capture surface past endCapture().
  private weak var cachedSurface: CGImage?
  private var cachedRGB: [UInt8]?

  func clearSurface() {
    cachedSurface = nil
    cachedRGB = nil
  }

  init(write: Bool) { handle = dp_new(write ? 1 : 0) }
  deinit { if let handle { dp_free(handle) } }

  func reset() {
    if let handle { dp_reset(handle) }
    video.stream = nil
    clearSurface()
  }

  // A mismatch can only prompt another read. Rust still requires an exact
  // pixel digest and the same one-use frame before authorizing an action.
  func differsFromCachedImage(_ image: CGImage) throws -> Bool {
    guard let cachedRGB else { return false }
    return try Self.rgb(image) != cachedRGB
  }

  func process(_ image: CGImage, _ payload: [String: Any], reuseSurface: Bool = false) throws -> [String: Any] {
    guard let handle else { throw Failure.invalidResponse }
    var input = payload
    input["width"] = image.width
    input["height"] = image.height
    let json = try JSONSerialization.data(withJSONObject: input)
    let bytes: [UInt8]
    if reuseSurface, image === cachedSurface, let cachedRGB {
      bytes = cachedRGB
    } else {
      clearSurface()
      bytes = try Self.rgb(image)
      if reuseSurface {
        cachedSurface = image
        cachedRGB = bytes
      }
    }
    video.image = image
    defer { video.finish() }
    let result = String(decoding: json, as: UTF8.self).withCString { text in
      bytes.withUnsafeBufferPointer { buffer in
        dp_process(
          handle, text, buffer.baseAddress, buffer.count,
          Unmanaged.passUnretained(video).toOpaque(), encodeVideo)
      }
    }
    return try decode(result)
  }

  func processAX(_ payload: Object) throws -> Object {
    guard let handle else { throw Failure.invalidResponse }
    let json = try JSONSerialization.data(withJSONObject: payload)
    return try decode(String(decoding: json, as: UTF8.self).withCString {
      dp_process(handle, $0, nil, 0, nil, nil)
    })
  }

  private func decode(_ result: UnsafeMutablePointer<CChar>?) throws -> Object {
    guard let result else { throw Failure.invalidResponse }
    defer { dp_release(result) }
    let data = Data(bytes: result, count: strlen(result))
    guard let reply = try JSONSerialization.jsonObject(with: data) as? [String: Any],
      reply["ok"] is Bool
    else { throw Failure.invalidResponse }
    if let packet = reply["video"] as? [String: Any],
      let kind = packet["kind"] as? String, kind != "hevc" && kind != "h264" && packet["hold"] as? Bool != true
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
    guard w > 0, h > 0, w <= 3840, h <= 2160 else { throw Failure.invalidSize }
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
    var bytes = [UInt8](repeating: 0, count: w * h * 3)
    var source = vImage_Buffer(data: data, height: UInt(h), width: UInt(w), rowBytes: w * 4)
    let status = bytes.withUnsafeMutableBytes { out in
      var dest = vImage_Buffer(data: out.baseAddress, height: UInt(h), width: UInt(w), rowBytes: w * 3)
      return vImageConvert_RGBA8888toRGB888(&source, &dest, vImage_Flags(kvImageNoFlags))
    }
    guard status == kvImageNoError else { throw Failure.render }
    return bytes
  }
}
