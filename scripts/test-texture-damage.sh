#!/bin/bash
# Exercise the macOS production pixel path without Flutter or screen capture.
set -euo pipefail
cd "$(dirname "$0")/.."
d=$(mktemp -d)
trap 'rm -rf "$d"' EXIT
{
cat <<'SWIFT'
import Cocoa
protocol FlutterTexture {}
protocol FlutterTextureRegistry: AnyObject {}
SWIFT
sed -n '/^import Accelerate/,/^private func onPlatform/{ /^private func onPlatform/!p; }' viewer/macos/Runner/MainFlutterWindow.swift
cat <<'SWIFT'

func check(_ frame: CVPixelBuffer, _ expected: [UInt32]) {
  precondition(CVPixelBufferLockBaseAddress(frame, .readOnly) == kCVReturnSuccess)
  defer { CVPixelBufferUnlockBaseAddress(frame, .readOnly) }
  let base = CVPixelBufferGetBaseAddress(frame)!
  let width = CVPixelBufferGetWidth(frame)
  for y in 0..<CVPixelBufferGetHeight(frame) {
    let row = base.advanced(by: y * CVPixelBufferGetBytesPerRow(frame)).assumingMemoryBound(to: UInt32.self)
    for x in 0..<width {
      let p = expected[y * width + x]
      let bgra = ((p & 0xff) << 16) | (p & 0xff00ff00) | ((p >> 16) & 0xff)
      precondition(row[x] == bgra, "stale pixel (\(x),\(y))")
    }
  }
}

func validate() {
  let w = 317, h = 213
  let surface = PilotSurface(w, h)!
  var rgba = [UInt32](repeating: 0xff405060, count: w * h)
  var held: [(CVPixelBuffer,[UInt32])] = []
  for n in 0..<120 {
    autoreleasepool {
      let x = n % 7 == 0 ? w - 1 : 29 * n % w
      let y = n % 7 == 0 ? h - 1 : 71 * n % h
      rgba[y*w+x] ^= 0x00123456
      let bad = n % 27 == 0
      if bad { rgba[0] ^= 0x00010101 }
      let ok = rgba.withUnsafeBytes {
        surface.publish($0.baseAddress!, bad ? -1 : Int32(x), Int32(y), Int32(x+1), Int32(y+1))
      }
      precondition(ok)
      let frame = surface.copyPixelBuffer()!.takeRetainedValue()
      check(frame, rgba)
      if n % 6 == 0 { held.append((frame, rgba)) }
      if held.count == 3 {
        let (old, snapshot) = held.removeFirst()
        check(old, snapshot)
      }
    }
  }
  for (old, snapshot) in held { check(old, snapshot) }
  held.removeAll()
  // Invalidate an otherwise reusable backing allocation. A seed change
  // must force refresh outside the next one-pixel damage rectangle.
  autoreleasepool {
    let frame = surface.copyPixelBuffer()!.takeRetainedValue()
    precondition(CVPixelBufferLockBaseAddress(frame, []) == kCVReturnSuccess)
    CVPixelBufferGetBaseAddress(frame)!.assumingMemoryBound(to: UInt32.self)[42] = 0
    CVPixelBufferUnlockBaseAddress(frame, [])
  }
  // Pin all five surfaces, then recover from an allocation failure.
  for _ in 0..<5 {
    let ok = rgba.withUnsafeBytes { surface.publish($0.baseAddress!, 0, 0, 1, 1) }
    precondition(ok)
    let frame = surface.copyPixelBuffer()!.takeRetainedValue()
    check(frame, rgba)
    held.append((frame, rgba))
  }
  rgba[w+1] ^= 0x0000ff00
  let dropped = rgba.withUnsafeBytes { surface.publish($0.baseAddress!, 1, 1, 2, 2) }
  precondition(!dropped)
  held.removeAll()
  let recovered = rgba.withUnsafeBytes { surface.publish($0.baseAddress!, 0, 0, 1, 1) }
  precondition(recovered)
  check(surface.copyPixelBuffer()!.takeRetainedValue(), rgba)
}

func bench(_ width: Int, _ height: Int) {
  let surface = PilotSurface(1920, 1200)!
  var pixels = [UInt32](repeating: 0xff123456, count: 1920 * 1200)
  var times: [UInt64] = []
  for n in 0..<140 {
    let x = min(n % 64,1920-width)
    pixels[x] ^= 0x00111111
    let start = DispatchTime.now().uptimeNanoseconds
    let ok = pixels.withUnsafeBytes {
      surface.publish($0.baseAddress!, Int32(x), 0, Int32(x+width), Int32(height))
    }
    precondition(ok)
    if n >= 20 { times.append(DispatchTime.now().uptimeNanoseconds-start) }
  }
  times.sort()
  print("region=\(width)x\(height),n=120,median_ns=\(times[59]),p95_ns=\(times[113])")
  check(surface.copyPixelBuffer()!.takeRetainedValue(), pixels)
}
validate()
print("pixel-check PASS")
bench(128, 128)
bench(860, 500)
bench(1920, 1200)
SWIFT
} >"$d/main.swift"
swiftc -swift-version 5 -O "$d/main.swift" -o "$d/bench"
for mode in 0 1 1 0; do
  echo "PILOT_TEXTURE_DAMAGE=$mode"
  PILOT_TEXTURE_DAMAGE=$mode "$d/bench"
done
