import Foundation
import CoreGraphics

@main
struct SurfaceBench {
  static func image(_ value: CGFloat) -> CGImage {
    let ctx = CGContext(data: nil, width: 1920, height: 1080, bitsPerComponent: 8,
      bytesPerRow: 0, space: CGColorSpaceCreateDeviceRGB(),
      bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)!
    ctx.setFillColor(red: value, green: 0, blue: 0, alpha: 1)
    ctx.fill(CGRect(x: 0, y: 0, width: 1920, height: 1080))
    return ctx.makeImage()!
  }

  static func main() throws {
    let a = image(0), b = image(1)
    for reuse in [false,true,true,false] {
      let core = PilotCore(write: false)
      var base: Any = NSNull()
      var times: [UInt64] = []
      for index in 0...81 {
        let request: [String: Any] = ["op":"encode", "base":base, "fastDesktop":true]
        let start = DispatchTime.now().uptimeNanoseconds
        let reply = try core.process(index == 81 ? b : a, ["request":request], reuseSurface:reuse)
        let elapsed = DispatchTime.now().uptimeNanoseconds-start
        let video = reply["video"] as! [String:Any]
        precondition(video["kind"] as? String == (index == 0 ? "full" : index == 81 ? "patch" : "same"))
        base = video["seq"]!
        if (6...80).contains(index) { times.append(elapsed/1000) }
      }
      core.reset()
      times.sort()
      print("surface,reuse=\(reuse),n=\(times.count),median_us=\(times[37]),p95_us=\(times[71])")
    }
  }
}
