import CoreGraphics
import CoreText
import Foundation

/// Synthetic framebuffer. Never opens a window or reads the user's display.
@main struct ScrollTest {
  static let width = 1000
  static let height = 680
  static let space = CGColorSpace(name: CGColorSpace.sRGB)!

  static func color(_ rgb: Int) -> CGColor {
    CGColor(colorSpace: space, components: [
      CGFloat((rgb >> 16) & 255) / 255, CGFloat((rgb >> 8) & 255) / 255,
      CGFloat(rgb & 255) / 255, 1,
    ])!
  }

  static func canvas() -> CGContext {
    CGContext(data: nil, width: width, height: height, bitsPerComponent: 8,
      bytesPerRow: width * 4, space: space,
      bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue)!
  }

  static func editor(offset: Int, typed: Int, caret: Bool) -> CGImage {
    let ctx = canvas()
    func fill(_ x: Int, _ y: Int, _ w: Int, _ h: Int, _ rgb: Int) {
      ctx.setFillColor(color(rgb))
      ctx.fill(CGRect(x: x, y: height - y - h, width: w, height: h))
    }
    func text(_ s: String, _ x: CGFloat, _ y: Int, _ rgb: Int,
              _ size: CGFloat = 13, _ face: String = "Menlo") -> CGFloat {
      let font = CTFontCreateWithName(face as CFString, size, nil)
      let attrs: [NSAttributedString.Key: Any] = [
        .init(kCTFontAttributeName as String): font,
        .init(kCTForegroundColorAttributeName as String): color(rgb),
      ]
      let line = CTLineCreateWithAttributedString(NSAttributedString(string: s, attributes: attrs))
      ctx.textPosition = CGPoint(x: x, y: CGFloat(height - y))
      CTLineDraw(line, ctx)
      return x + CTLineGetTypographicBounds(line, nil, nil, nil)
    }

    let ink = 0xd6dfed, dim = 0x8599af, accent = 0x52dfc3
    let keyword = 0xd0a6ff, type = 0x84cafa, literal = 0xffbd85
    fill(0, 0, 1000, 680, 0x101722)
    fill(0, 0, 1000, 40, 0x1e2939)
    for (i, tint) in [0xf87378, 0xffca68, 0x5cce96].enumerated() {
      ctx.setFillColor(color(tint))
      ctx.fillEllipse(in: CGRect(x: 18 + 19 * i, y: 654, width: 12, height: 12))
    }
    _ = text("Orchard    /    Sources    /    RenderGraph.swift", 305, 25, ink, 12)
    _ = text("main", 928, 25, accent, 12)
    fill(0, 40, 1000, 32, 0x182131)
    fill(0, 40, 182, 32, 0x101722)
    fill(0, 40, 182, 2, accent)
    _ = text("RenderGraph.swift", 21, 61, 0xffffff, 12)
    _ = text("Texture.swift       Pipeline.swift", 210, 61, dim, 12)
    _ = text("SWIFT   /   UTF-8", 846, 60, dim, 11)
    fill(62, 72, 1, 582, 0x243246)
    ctx.saveGState()
    ctx.clip(to: CGRect(x: 0, y: 26, width: 1000, height: 582))
    for i in 0..<54 {
      let y = 94 + 21 * i - offset
      if y < 66 || y > 672 { continue }
      let block = i / 9
      let layer = ["Bloom", "Haze", "Caustics", "Shadows", "Reflections", "Grain"][block]
      let active = i == 14
      if active { fill(63, y - 15, 937, 21, 0x1d3244) }
      _ = text(String(format: "%3d", i + 1), 19, y, active ? accent : dim, 12)
      var x: CGFloat = 84
      func token(_ s: String, _ tint: Int) { x = text(s, x, y, tint) }
      switch i % 9 {
      case 0:
        token("// Pass \(block + 1)   /   \(layer)   ·   Resolve the previous frame before blending the new layer.", dim)
      case 1:
        token("private func ", keyword)
        token("render\(layer)", accent)
        token("(_ source: ", ink)
        token("Texture", type)
        token(", into target: ", ink)
        token("RenderTarget", type)
        token(") throws {", ink)
      case 2:
        token("    guard let ", keyword)
        token("encoder = context.makeEncoder(label: ", ink)
        token("\"\(layer.lowercased())\"", literal)
        token(") else { throw RenderError.unavailable }", ink)
      case 3:
        token("    defer ", keyword)
        token("{ encoder.endEncoding() }", ink)
      case 4:
        token("    let ", keyword)
        token("region = source.bounds.intersection(target.viewport).insetBy(dx: ", ink)
        token("\(block * 4)", literal)
        token(", dy: ", ink)
        token("\(block * 3)", literal)
        token(")", ink)
      case 5:
        token("    let ", keyword)
        token("opacity: ", ink)
        token("Float", type)
        token(" = ", ink)
        token(active ? "0." + "875".prefix(typed) : "0.\(72 + block)", literal)
        if active && caret { fill(Int(x.rounded()) + 1, y - 13, 2, 17, accent) }
      case 6:
        token("    try ", keyword)
        token("encoder.compose(source, over: target, in: region, opacity: opacity, time: clock.seconds)", ink)
      case 7:
        token("    profiler.record(frame: frameIndex, layer: ", ink)
        token("\"\(layer)\"", literal)
        token(", pixels: region.width * region.height)", ink)
      default:
        token("}", ink)
      }
    }
    ctx.restoreGState()
    fill(0, 654, 1000, 26, 0x1e2939)
    _ = text("Orchard   /   0 errors    0 warnings", 18, 671, accent, 11)
    _ = text("Ln 15    Spaces 4    Swift 5    macOS", 721, 671, ink, 11)
    return ctx.makeImage()!
  }

  static func motion(_ frame: Int) -> CGImage {
    let ctx = canvas()
    let t = CGFloat(frame)
    let colors = [0x162556, 0x1bbacd, 0x5734ae, 0xff7764, 0x101531].map(color)
    let gradient = CGGradient(colorsSpace: space, colors: colors as CFArray, locations: nil)!
    ctx.drawLinearGradient(gradient,
      start: CGPoint(x: -320 + 31*t, y: -60), end: CGPoint(x: 1020 + 31*t, y: 760),
      options: [.drawsBeforeStartLocation, .drawsAfterEndLocation])
    ctx.setAlpha(0.25)
    for i in 0..<48 {
      let x = (i * 193 + frame * (19 + i % 12)) % 1320 - 160
      let y = (i * 131 + frame * 17) % 920 - 120
      let radius = 20 + i * 47 % 143
      ctx.setFillColor(colors[i % colors.count])
      ctx.fillEllipse(in: CGRect(x: x, y: y, width: radius * 2, height: radius * 2))
    }
    return ctx.makeImage()!
  }

  #if LIVE_TEST
  @MainActor final class ScrollTarget:Target {
    var index=0
    func snapshot() throws -> Object {
      let window:Object=["title":"RenderGraph.swift • Mac preview","xid":0,"rect":[0,0,width,height]]
      return ["window":window,"controls":[]]
    }
    func grab() async throws ->CGImage {
      let n=index % 36
      index+=1
      switch n {
      case 0...2:return editor(offset:0,typed:0,caret:true)
      case 3...5:return editor(offset:0,typed:n-2,caret:true)
      case 6...17:return editor(offset:17*(n-5),typed:3,caret:true)
      case 18...23:return editor(offset:204,typed:3,caret:n==19)
      default:return motion(min(n-24,9))
      }
    }
    func act(_ id:String,op:String,value:String?) throws {throw PilotError.read_only}
  }
  @MainActor static func main() async throws {
    let live=LiveSession(ScrollTarget(),write:false)
    let socket=try LocalSocket(path:CommandLine.arguments[1]){ request in await live.dispatch(request) }
    try await Task.sleep(nanoseconds:120_000_000_000)
    socket.stop()
  }
  #else
  static func main() throws {
    let enc = Delta()
    var base: Int?
    func emit(_ phase: String, _ image: CGImage) throws {
      let packet = try enc.encode(image, base: base, codecs: ["h264", "hevc"])
      let ref = try Delta().encode(image, base: nil)
      base = packet["seq"] as? Int
      let row: [String:Any] = [
        "phase": phase, "packet": packet, "reference": ref["sha256"] as! String,
        "fullBytes": try JSONSerialization.data(withJSONObject: ref).count,
      ]
      var line = try JSONSerialization.data(withJSONObject: row)
      line.append(10)
      FileHandle.standardOutput.write(line)
    }
    let initial = editor(offset: 0, typed: 0, caret: true)
    for _ in 0..<3 { try emit("idle", initial) }
    for n in 1...3 { try emit("typing", editor(offset: 0, typed: n, caret: true)) }
    for n in 1...12 { try emit("scroll", editor(offset: 17*n, typed: 3, caret: true)) }
    for n in 0..<3 { try emit("blink", editor(offset: 204, typed: 3, caret: n == 1)) }
    let settled = editor(offset: 204, typed: 3, caret: false)
    for _ in 0..<3 { try emit("still", settled) }
    for n in 0..<10 { try emit("video", motion(n)) }
    let last = motion(9)
    for _ in 0..<2 { try emit("video_still", last) }
  }
  #endif
}
