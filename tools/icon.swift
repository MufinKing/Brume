// Makes the flat icon and the bare mark from assets/logo.jpg. Then tools/car.m makes the catalog:
//   swift tools/icon.swift assets/logo.jpg <out dir>
//   clang -fobjc-arc -framework AppKit tools/car.m -o <out dir>/car && <out dir>/car <out dir>/mark.png assets/Assets.car
//
// Brume.icns only serves macOS versions that don't read layered icons.
import AppKit

let src = NSBitmapImageRep(data: try! Data(contentsOf: URL(fileURLWithPath: CommandLine.arguments[1])))!
let out = URL(fileURLWithPath: CommandLine.arguments[2])
let (w, h) = (src.pixelsWide, src.pixelsHigh)
let space = CGColorSpace(name: CGColorSpace.sRGB)!
func context(_ w: Int, _ h: Int) -> CGContext {
    CGContext(data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: w * 4, space: space, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
}

// The paper is grey and the mark is orange, so how far red is above blue says how much ink a pixel has.
let c = context(w, h)
c.draw(src.cgImage!, in: CGRect(x: 0, y: 0, width: w, height: h))
let p = c.data!.bindMemory(to: UInt8.self, capacity: w * h * 4)
let ink = (0..<w * h).map { Double(p[$0 * 4]) - Double(p[$0 * 4 + 2]) }
let full = ink.sorted()[Int(Double(w * h) * 0.97)]
var (x0, y0, x1, y1) = (w, h, 0, 0)
for i in 0..<w * h {
    // The ends of the range drop paper grain and flatten the inside of the mark.
    let a = min(max((ink[i] / full - 0.12) / 0.74, 0), 1)
    if a > 0.5 { x0 = min(x0, i % w); x1 = max(x1, i % w); y0 = min(y0, i / w); y1 = max(y1, i / w) }
    for (k, v) in [223.0, 83.0, 28.0].enumerated() { p[i * 4 + k] = UInt8(v * a) }
    p[i * 4 + 3] = UInt8(255 * a)
}
let mark = c.makeImage()!.cropping(to: CGRect(x: x0 - 2, y: y0 - 2, width: x1 - x0 + 5, height: y1 - y0 + 5))!
print("mark \(x0)...\(x1) x \(y0)...\(y1), full ink \(full)")

func rgb(_ v: Int) -> CGColor { CGColor(srgbRed: Double(v >> 16) / 255, green: Double(v >> 8 & 255) / 255, blue: Double(v & 255) / 255, alpha: 1) }
/// Apple's icon grid: an 824-point rounded square centred in 1024, with a soft shadow.
func icon(_ n: Int, _ top: Int, _ bottom: Int) -> CGImage {
    let c = context(n, n), s = Double(n) / 1024
    c.scaleBy(x: s, y: s)
    c.interpolationQuality = .high
    let body = CGRect(x: 100, y: 100, width: 824, height: 824)
    let shape = CGPath(roundedRect: body, cornerWidth: 185, cornerHeight: 185, transform: nil)
    c.saveGState()
    c.setShadow(offset: CGSize(width: 0, height: -10 * s), blur: 20 * s, color: CGColor(gray: 0, alpha: 0.3))
    c.addPath(shape); c.setFillColor(rgb(bottom)); c.fillPath()
    c.restoreGState()
    c.saveGState()
    c.addPath(shape); c.clip()
    c.drawLinearGradient(CGGradient(colorsSpace: space, colors: [rgb(top), rgb(bottom)] as CFArray, locations: nil)!, start: CGPoint(x: 0, y: 924), end: CGPoint(x: 0, y: 100), options: [])
    c.restoreGState()
    let k = 560 / Double(max(mark.width, mark.height))
    let (mw, mh) = (Double(mark.width) * k, Double(mark.height) * k)
    c.draw(mark, in: CGRect(x: 512 - mw / 2, y: 512 - mh / 2, width: mw, height: mh))
    return c.makeImage()!
}
func run(_ tool: String, _ args: String...) {
    let p = try! Process.run(URL(fileURLWithPath: tool), arguments: args)
    p.waitUntilExit()
    precondition(p.terminationStatus == 0, tool)
}
/// Writes out/<name>.icns with every size taken from `draw`.
func icns(_ name: String, _ draw: (Int) -> CGImage) {
    let set = out.appendingPathComponent("\(name).iconset")
    try! FileManager.default.createDirectory(at: set, withIntermediateDirectories: true)
    for n in [16, 32, 128, 256, 512] {
        for (px, suffix) in [(n, ""), (n * 2, "@2x")] {
            let r = NSBitmapImageRep(cgImage: draw(px))
            try! r.representation(using: .png, properties: [:])!.write(to: set.appendingPathComponent("icon_\(n)x\(n)\(suffix).png"))
        }
    }
    run("/usr/bin/iconutil", "-c", "icns", set.path, "-o", out.appendingPathComponent("\(name).icns").path)
}
icns("Brume") { icon($0, 0xFFFFFF, 0xF1F0EA) }

// The mark alone, for the layered icon.
let cc = context(1024, 1024); cc.interpolationQuality = .high
let k = 696 / Double(max(mark.width, mark.height))
let (mw, mh) = (Double(mark.width) * k, Double(mark.height) * k)
cc.draw(mark, in: CGRect(x: 512 - mw / 2, y: 512 - mh / 2, width: mw, height: mh))
try! NSBitmapImageRep(cgImage: cc.makeImage()!).representation(using: .png, properties: [:])!.write(to: out.appendingPathComponent("mark.png"))
