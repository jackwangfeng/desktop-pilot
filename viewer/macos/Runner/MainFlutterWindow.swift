import Cocoa
import FlutterMacOS

class MainFlutterWindow: MinimizingWindow {
  private var transferChannel: FlutterMethodChannel?
  private var receivingDrops = false

  @objc func draggingEntered(_ sender: NSDraggingInfo) -> NSDragOperation {
    return receivingDrops && sender.draggingPasteboard.canReadObject(
      forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]) ? .copy : []
  }

  @objc func performDragOperation(_ sender: NSDraggingInfo) -> Bool {
    guard receivingDrops,
          let files = sender.draggingPasteboard.readObjects(
            forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]) as? [URL],
          files.count == 1, files[0].isFileURL else { return false }
    transferChannel?.invokeMethod("drop", arguments: files[0].path)
    return true
  }

  private func transfer(_ call: FlutterMethodCall, result: FlutterResult) {
    switch call.method {
    case "listen":
      receivingDrops = call.arguments as? Bool == true
      if receivingDrops { registerForDraggedTypes([.fileURL]) }
      else { unregisterDraggedTypes() }
      result(true)
    case "read":
      let board = NSPasteboard.general
      guard board.availableType(from: [.png, .tiff]) != nil,
            let image = NSImage(pasteboard: board),
            let cg = image.cgImage(forProposedRect: nil, context: nil, hints: nil),
            cg.width <= 16384, cg.height <= 16384, cg.width * cg.height <= 16777216,
            let png = NSBitmapImageRep(cgImage: cg).representation(using: .png, properties: [:]),
            png.count <= 32 * 1024 * 1024
      else { result(nil); return }
      result(FlutterStandardTypedData(bytes: png))
    case "write":
      guard let png = call.arguments as? FlutterStandardTypedData,
            png.data.count <= 32 * 1024 * 1024, let image = NSImage(data: png.data)
      else { result(false); return }
      NSPasteboard.general.clearContents()
      result(NSPasteboard.general.writeObjects([image]))
    default:
      result(FlutterMethodNotImplemented)
    }
  }

  private var closeChannel: FlutterMethodChannel?
  override func performClose(_ sender: Any?) {
    if attachedSheet == nil { closeChannel?.invokeMethod("disconnectViewer", arguments: nil) }
    super.performClose(sender)
  }

  private var cursorChannel: FlutterMethodChannel?
  private var remoteCursor: NSCursor?

  private func cursor(_ call: FlutterMethodCall, result: FlutterResult) {
    guard call.method == "apply", let args = call.arguments as? [Any], args.count == 5,
      let w = args[0] as? Int, let h = args[1] as? Int,
      let x = args[2] as? Int, let y = args[3] as? Int,
      (1...96).contains(w), (1...96).contains(h), (0..<w).contains(x), (0..<h).contains(y),
      let bytes = args[4] as? FlutterStandardTypedData, bytes.data.count == w*h*4,
      let provider = CGDataProvider(data: bytes.data as CFData),
      let image = CGImage(width:w,height:h,bitsPerComponent:8,bitsPerPixel:32,bytesPerRow:w*4,
        space:CGColorSpaceCreateDeviceRGB(),bitmapInfo:CGBitmapInfo(rawValue:
        CGBitmapInfo.byteOrder32Little.rawValue | CGImageAlphaInfo.premultipliedFirst.rawValue),
        provider:provider,decode:nil,shouldInterpolate:false,intent:.defaultIntent)
    else {
      remoteCursor = nil
      NSCursor.arrow.set()
      result(nil)
      return
    }
    remoteCursor = NSCursor(image:NSImage(cgImage:image,size:NSSize(width:w,height:h)),
                            hotSpot:NSPoint(x:x,y:y))
    remoteCursor?.set()
    result(nil)
  }

  override func awakeFromNib() {
    let flutterViewController = FlutterViewController()
    let windowFrame = self.frame
    self.contentViewController = flutterViewController
    self.setFrame(windowFrame, display: true)

    closeChannel = FlutterMethodChannel(name:"desktop_pilot/window",
      binaryMessenger:flutterViewController.engine.binaryMessenger)
    cursorChannel = FlutterMethodChannel(name:"desktop_pilot/cursor",
      binaryMessenger:flutterViewController.engine.binaryMessenger)
    cursorChannel?.setMethodCallHandler { [weak self] call, reply in
      self?.cursor(call, result:reply)
    }
    transferChannel = FlutterMethodChannel(name: "desktop_pilot/transfer",
      binaryMessenger: flutterViewController.engine.binaryMessenger)
    transferChannel?.setMethodCallHandler { [weak self] call, reply in
      self?.transfer(call, result: reply)
    }
    RegisterGeneratedPlugins(registry: flutterViewController)
    PilotSurface.registry = flutterViewController.registrar(forPlugin: "PilotSurface").textures

    super.awakeFromNib()
    identifier = NSUserInterfaceItemIdentifier("DesktopPilotMain")
  }
}

import Accelerate
import CoreVideo
import IOSurface

// Flutter retains published buffers on the raster thread. Never overwrite a
// buffer in flight, even if the next frame contains just a small delta.
private final class PilotSurface: NSObject, FlutterTexture {
  static weak var registry: FlutterTextureRegistry?
  static var surfaces: [Int64: PilotSurface] = [:] // main thread only
  private let lock = NSLock()
  private var latest: CVPixelBuffer?
  private let pool: CVPixelBufferPool

  // The pool may create a fresh CVPixelBuffer wrapper for an old IOSurface.
  // Track the backing allocation weakly, never just its recyclable integer ID.
  // Main thread only. Each slot accumulates every update since its last write.
  private final class Slot {
    weak var surface: IOSurfaceRef?
    let seed: UInt32
    var pending = CGRect.null
    init(_ surface: IOSurfaceRef) {
      self.surface = surface
      seed = IOSurfaceGetSeed(surface)
    }
  }

  private static let capacity = 5
  private var slots: [Slot] = []
  private let incremental = ProcessInfo.processInfo.environment["PILOT_TEXTURE_DAMAGE"] != "0"
  let width: Int
  let height: Int

  init?(_ w: Int, _ h: Int) {
    guard (1...3840).contains(w), (1...2160).contains(h) else { return nil }
    width = w
    height = h
    var created: CVPixelBufferPool?
    let attrs: [CFString: Any] = [
      kCVPixelBufferWidthKey: w, kCVPixelBufferHeightKey: h,
      kCVPixelBufferPixelFormatTypeKey: kCVPixelFormatType_32BGRA,
      kCVPixelBufferMetalCompatibilityKey: true,
      kCVPixelBufferIOSurfacePropertiesKey: [:] as [String: Any]
    ]
    guard CVPixelBufferPoolCreate(nil, nil, attrs as CFDictionary, &created) == kCVReturnSuccess,
          let created = created else { return nil }
    pool = created
    super.init()
  }

  func copyPixelBuffer() -> Unmanaged<CVPixelBuffer>? {
    lock.lock()
    defer { lock.unlock() }
    guard let frame = latest else { return nil }
    return Unmanaged.passRetained(frame)
  }

  func publish(_ pixels: UnsafeRawPointer, _ l: Int32, _ t: Int32, _ r: Int32, _ b: Int32) -> Bool {
    // A failed upload must invalidate every outstanding delta chain.
    var committed = false
    defer { if !committed { slots.removeAll() } }
    var output: CVPixelBuffer?
    let limit = [kCVPixelBufferPoolAllocationThresholdKey: Self.capacity] as CFDictionary
    guard CVPixelBufferPoolCreatePixelBufferWithAuxAttributes(nil, pool, limit, &output) == kCVReturnSuccess,
          let buffer = output else { return false }

    let full = CGRect(x: 0, y: 0, width: width, height: height)
    let valid = l >= 0 && t >= 0 && l < r && t < b && Int(r) <= width && Int(b) <= height
    let damage = valid ? CGRect(x: Int(l), y: Int(t), width: Int(r-l), height: Int(b-t)) : full
    let backing = incremental ? CVPixelBufferGetIOSurface(buffer)?.takeUnretainedValue() : nil
    var region = full
    // A write lock increments the seed. Check it before locking, while the
    // pool guarantees exclusive use. New or externally changed surfaces
    // always receive the complete validated image.
    slots.removeAll { slot in
      guard let surface = slot.surface else { return true }
      if surface === backing {
        if slot.seed == IOSurfaceGetSeed(surface) {
          region = slot.pending.union(damage)
        }
        return true
      }
      slot.pending = slot.pending.union(damage)
      return false
    }
    guard CVPixelBufferLockBaseAddress(buffer, []) == kCVReturnSuccess else { return false }
    let x = Int(region.minX), y = Int(region.minY)
    let w = UInt(region.width), h = UInt(region.height)
    let stride = CVPixelBufferGetBytesPerRow(buffer)
    let offset = (y * width + x) * 4
    var src = vImage_Buffer(data: UnsafeMutableRawPointer(mutating: pixels.advanced(by: offset)),
                            height: h, width: w, rowBytes: width * 4)
    var dst = vImage_Buffer(data: CVPixelBufferGetBaseAddress(buffer)?.advanced(by: y * stride + x * 4),
                            height: h, width: w, rowBytes: stride)
    let status = vImagePermuteChannels_ARGB8888(&src, &dst, [2, 1, 0, 3], vImage_Flags(kvImageNoFlags))
    guard CVPixelBufferUnlockBaseAddress(buffer, []) == kCVReturnSuccess,
          status == kvImageNoError else { return false }
    if let backing {
      if slots.count >= Self.capacity { slots.removeFirst() }
      slots.append(Slot(backing))
    }
    committed = true
    lock.lock()
    latest = buffer
    lock.unlock()
    return true
  }
}

private func onPlatform<T>(_ body: () -> T) -> T {
  if Thread.isMainThread { return body() }
  return DispatchQueue.main.sync(execute: body)
}

@_cdecl("pilot_texture_create")
public func pilotTextureCreate(_ w: Int32, _ h: Int32) -> Int64 {
  onPlatform {
    guard let registry = PilotSurface.registry, let surface = PilotSurface(Int(w), Int(h)) else { return -1 }
    let id = registry.register(surface)
    guard id > 0 else { return -1 }
    PilotSurface.surfaces[id] = surface
    return id
  }
}

@_cdecl("pilot_texture_update")
public func pilotTextureUpdate(_ id: Int64, _ pixels: UnsafeRawPointer?, _ w: Int32, _ h: Int32,
                               _ l: Int32, _ t: Int32, _ r: Int32, _ b: Int32) -> Int32 {
  onPlatform {
    guard let registry = PilotSurface.registry, let surface = PilotSurface.surfaces[id],
          surface.width == Int(w), surface.height == Int(h),
          let pixels = pixels, surface.publish(pixels, l, t, r, b) else { return 0 }
    registry.textureFrameAvailable(id)
    return 1
  }
}

@_cdecl("pilot_texture_close")
public func pilotTextureClose(_ id: Int64) {
  onPlatform {
    if PilotSurface.surfaces.removeValue(forKey: id) != nil {
      PilotSurface.registry?.unregisterTexture(id)
    }
  }
}
