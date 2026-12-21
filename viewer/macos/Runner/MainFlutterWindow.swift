import Cocoa
import FlutterMacOS

class MainFlutterWindow: MinimizingWindow {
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
    RegisterGeneratedPlugins(registry: flutterViewController)

    super.awakeFromNib()
    identifier = NSUserInterfaceItemIdentifier("DesktopPilotMain")
  }
}
