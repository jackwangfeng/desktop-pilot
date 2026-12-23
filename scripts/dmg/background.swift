import AppKit

// Finder supplies the actual draggable icons and their translated labels.
let output = URL(fileURLWithPath: CommandLine.arguments[1])
let version = CommandLine.arguments[2]
let blue = NSColor(srgbRed: 0.125, green: 0.373, blue: 0.89, alpha: 1)
let ink = NSColor(srgbRed: 0.098, green: 0.161, blue: 0.255, alpha: 1)
let muted = NSColor(srgbRed: 0.345, green: 0.42, blue: 0.525, alpha: 1)

func centered(_ text: String, y: CGFloat, size: CGFloat, weight: NSFont.Weight, color: NSColor) {
    let label = NSAttributedString(string: text, attributes: [
        .font: NSFont.systemFont(ofSize: size, weight: weight), .foregroundColor: color
    ])
    label.draw(at: NSPoint(x: 330 - label.size().width / 2, y: y - label.size().height / 2))
}

for scale in [1, 2] {
    let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 660 * scale,
        pixelsHigh: 400 * scale, bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true,
        isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    bitmap.size = NSSize(width: 660, height: 400)
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: bitmap)
    let wash = NSColor(srgbRed: 0.91, green: 0.945, blue: 1, alpha: 1)
    NSGradient(starting: .white, ending: wash)!.draw(in: NSRect(origin: .zero, size: bitmap.size), angle: 90)
    centered("安装 DesktopPilot", y: 344, size: 26, weight: .semibold, color: ink)
    centered("将左侧图标拖入右侧的「应用程序」文件夹", y: 306, size: 15, weight: .regular, color: muted)
    blue.setStroke()
    let arrow = NSBezierPath()
    arrow.lineWidth = 4.5
    arrow.lineCapStyle = .round
    arrow.lineJoinStyle = .round
    arrow.move(to: NSPoint(x: 300, y: 202))
    arrow.line(to: NSPoint(x: 360, y: 202))
    arrow.move(to: NSPoint(x: 346, y: 216))
    arrow.line(to: NSPoint(x: 360, y: 202))
    arrow.line(to: NSPoint(x: 346, y: 188))
    arrow.stroke()
    centered("DesktopPilot  \(version)    ·    macOS", y: 35, size: 13, weight: .medium, color: muted)
    NSGraphicsContext.restoreGraphicsState()
    let file = scale == 1 ? "install.png" : "install@2x.png"
    try bitmap.representation(using: .png, properties: [:])!.write(to: output.appendingPathComponent(file))
}
