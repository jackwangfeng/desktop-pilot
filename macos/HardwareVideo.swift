import CoreGraphics
import Foundation
import VideoToolbox

/// One continuous hardware stream per connection. Call encode serially.
final class HardwareVideo {
  private enum Failure: Error {
    case invalidFormat, status(OSStatus), unavailable, badBuffer, noOutput, malformedNAL
  }

  private static func check(_ status: OSStatus) throws {
    if status != noErr { throw Failure.status(status) }
  }

  private let session: VTCompressionSession
  private let width: Int
  private let height: Int
  private let hevc: Bool
  private var index: Int64 = 0
  private var needsIDR = true

  init(width: Int, height: Int, codec: String) throws {
    // 4:2:0 hardware silently crops odd dimensions. Reject before stream setup.
    guard ["h264", "hevc"].contains(codec), width % 2 == 0, height % 2 == 0, (1...8192).contains(width),
          (1...8192).contains(height) else { throw Failure.invalidFormat }
    self.width = width
    self.height = height
    hevc = codec == "hevc"
    let spec: [CFString: Any] = [
      kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder: true,
    ]
    let attributes: [CFString: Any] = [
      kCVPixelBufferPixelFormatTypeKey: kCVPixelFormatType_32BGRA,
      kCVPixelBufferIOSurfacePropertiesKey: [:] as [String: Any],
    ]
    var created: VTCompressionSession?
    try Self.check(VTCompressionSessionCreate(
      allocator: nil, width: Int32(width), height: Int32(height),
      codecType: hevc ? kCMVideoCodecType_HEVC : kCMVideoCodecType_H264,
      encoderSpecification: spec as CFDictionary,
      imageBufferAttributes: attributes as CFDictionary,
      compressedDataAllocator: nil, outputCallback: nil, refcon: nil,
      compressionSessionOut: &created))
    guard let created else { throw Failure.unavailable }
    session = created
    let props: [CFString: Any] = [
      kVTCompressionPropertyKey_RealTime: true,
      kVTCompressionPropertyKey_MaxFrameDelayCount: 0,
      kVTCompressionPropertyKey_AllowFrameReordering: false,
      kVTCompressionPropertyKey_ExpectedFrameRate: 30,
      kVTCompressionPropertyKey_AverageBitRate: max(500_000, width * height * 5),
    ]
    try Self.check(VTSessionSetProperties(session, propertyDictionary: props as CFDictionary))
    try Self.check(VTCompressionSessionPrepareToEncodeFrames(session))
    var hardware: CFTypeRef?
    try Self.check(withUnsafeMutablePointer(to: &hardware) { VTSessionCopyProperty(session,
      key: kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder,
      allocator: nil, valueOut: $0) })
    guard hardware as? Bool == true else { throw Failure.unavailable }
  }

  deinit { VTCompressionSessionInvalidate(session) }

  private func render(_ image: CGImage) throws -> CVPixelBuffer {
    guard image.width == width, image.height == height,
          let pool = VTCompressionSessionGetPixelBufferPool(session) else { throw Failure.invalidFormat }
    var buffer: CVPixelBuffer?
    try Self.check(CVPixelBufferPoolCreatePixelBuffer(nil, pool, &buffer))
    guard let buffer, CVPixelBufferGetPixelFormatType(buffer) == kCVPixelFormatType_32BGRA
    else { throw Failure.badBuffer }
    try Self.check(CVPixelBufferLockBaseAddress(buffer, []))
    defer { CVPixelBufferUnlockBaseAddress(buffer, []) }
    let flags = CGImageAlphaInfo.noneSkipFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue
    guard let memory = CVPixelBufferGetBaseAddress(buffer),
          let ctx = CGContext(data: memory, width: width, height: height, bitsPerComponent: 8,
            bytesPerRow: CVPixelBufferGetBytesPerRow(buffer), space: CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: flags) else { throw Failure.badBuffer }
    let bounds = CGRect(x: 0, y: 0, width: width, height: height)
    ctx.setFillColor(red: 0, green: 0, blue: 0, alpha: 1)
    ctx.fill(bounds)
    ctx.draw(image, in: bounds)
    return buffer
  }

  private final class Output: @unchecked Sendable {
    let ready = DispatchSemaphore(value: 0)
    var sample: CMSampleBuffer?
    var status: OSStatus = noErr
  }

  func encode(_ image: CGImage) throws -> Data {
    let buffer = try render(image)
    let output = Output()
    let time = CMTime(value: index, timescale: 30)
    let options: CFDictionary? = needsIDR ? [kVTEncodeFrameOptionKey_ForceKeyFrame: true] as CFDictionary : nil
    index += 1
    needsIDR = true
    try Self.check(VTCompressionSessionEncodeFrame(session, imageBuffer: buffer,
      presentationTimeStamp: time, duration: CMTime(value: 1, timescale: 30),
      frameProperties: options, infoFlagsOut: nil) { status, _, sample in
        output.status = status
        output.sample = sample
        output.ready.signal()
      })
    guard output.ready.wait(timeout: .now() + 2) == .success else { throw Failure.noOutput }
    try Self.check(output.status)
    guard let sample = output.sample else { throw Failure.noOutput }
    let data = try annexB(sample)
    needsIDR = false
    return data
  }

  private func annexB(_ sample: CMSampleBuffer) throws -> Data {
    guard let format = CMSampleBufferGetFormatDescription(sample),
          let block = CMSampleBufferGetDataBuffer(sample) else { throw Failure.badBuffer }
    let prefix: [UInt8] = [0, 0, 0, 1]
    var data = Data()
    let attachments = CMSampleBufferGetSampleAttachmentsArray(sample, createIfNecessary: false)
      as? [[CFString: Any]]
    let sync = attachments?.first?[kCMSampleAttachmentKey_NotSync] as? Bool != true
    var count = 0
    var header: Int32 = 0
    var i = 0
    repeat {
      var pointer: UnsafePointer<UInt8>?
      var size = 0
      if hevc {
        try Self.check(CMVideoFormatDescriptionGetHEVCParameterSetAtIndex(format,
          parameterSetIndex: i, parameterSetPointerOut: &pointer, parameterSetSizeOut: &size,
          parameterSetCountOut: &count, nalUnitHeaderLengthOut: &header))
      } else {
        try Self.check(CMVideoFormatDescriptionGetH264ParameterSetAtIndex(format,
          parameterSetIndex: i, parameterSetPointerOut: &pointer, parameterSetSizeOut: &size,
          parameterSetCountOut: &count, nalUnitHeaderLengthOut: &header))
      }
      guard let pointer, size > 0 else { throw Failure.malformedNAL }
      if sync {
        data.append(contentsOf: prefix)
        data.append(pointer, count: size)
      }
      i += 1
    } while sync && i < count
    let length = CMBlockBufferGetDataLength(block)
    guard (1...4).contains(header), length > 0 else { throw Failure.malformedNAL }
    var bytes = [UInt8](repeating: 0, count: length)
    try Self.check(CMBlockBufferCopyDataBytes(block, atOffset: 0, dataLength: length, destination: &bytes))
    var pos = 0
    while pos < length {
      guard pos + Int(header) <= length else { throw Failure.malformedNAL }
      var size = 0
      for _ in 0..<header {
        size = (size << 8) | Int(bytes[pos])
        pos += 1
      }
      guard size > 0, size <= length - pos else { throw Failure.malformedNAL }
      data.append(contentsOf: prefix)
      data.append(contentsOf: bytes[pos..<(pos + size)])
      pos += size
    }
    return data
  }
}
