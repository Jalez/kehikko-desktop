// C3, phase 1: can a GPU texture (an IOSurface) be shown inside the app's window, under the WKWebView's own HTML,
// in a container the page moves, folds and draws a menu over — and at what cost?
//
// WKWebView cannot draw an IOSurface inside its page: no API puts a native texture into the DOM. So the texture
// goes in a native layer UNDER a transparent webview, in the same window, and the page leaves the container's body
// transparent (a hole). The page reports the hole's rectangle every frame; the layer follows it. HTML drawn over
// the hole (a menu) is in the webview, above the layer, so it covers the texture as it would cover the page.
//
// This is what the shell (Tauri, wry's WKWebView in an NSWindow) would do; Swift here only to keep the spike small.
// The texture is drawn by Metal at the display's rate, standing in for Chromium's off-screen frames (phase 2).
//
//   composite <surface|none> <seconds> <out.json> [capture-dir] [delay-frames]
//
// Writes one JSON object: frames presented, gaps, GPU time, the processor time of this process and of WebKit's,
// and, when a capture directory is given, how well the texture fit the hole in window captures taken while moving.

import AppKit
import IOSurface
import Metal
import QuartzCore
import WebKit

let args = CommandLine.arguments
let mode = args.count > 1 ? args[1] : "surface"
let seconds = args.count > 2 ? Double(args[2]) ?? 6 : 6
let outPath = args.count > 3 ? args[3] : "/tmp/c3.json"
let captureDir = args.count > 4 ? args[4] : nil
/// Display frames to hold each move of the layer back, so it lands when WebKit shows the page's own move.
let delayFrames = args.count > 5 ? Int(args[5]) ?? 0 : 0

let WIN = NSSize(width: 1000, height: 700)

// The page: a dark canvas, one container with a header and a transparent body (the hole), and a menu that opens over
// the hole. The container moves on a circle and folds for a second near the end; every animation frame the page says
// where the hole is (CSS pixels, from the top left of the view), or that it is hidden.
let PAGE = """
<!doctype html><html><head><style>
html,body{margin:0;height:100%;background:transparent;overflow:hidden;font:13px system-ui}
#canvas{position:absolute;inset:0;background:transparent}
#box{position:absolute;left:100px;top:80px;width:560px;border:3px solid rgb(0,200,0);background:transparent}
#head{height:28px;background:rgb(0,200,0);color:#000;padding:4px 8px;box-sizing:border-box}
#hole{height:360px;background:transparent}
#menu{position:absolute;left:180px;top:40px;width:200px;height:140px;background:rgb(255,255,0);border:1px solid #000;z-index:2}
.folded #hole{height:0}
/* Everything outside the box is the canvas: drawn opaque, so a texture showing there is the layer overhanging. */
#back{position:absolute;inset:0;background:rgb(30,30,60)}
</style></head><body>
<div id="back"></div>
<div id="canvas"><div id="box"><div id="head">Browser — a container</div><div id="hole"></div><div id="menu">A menu over the page</div></div></div>
<script>
/* The page's background is opaque except where the hole is: cut it with a clip-path that follows the hole. */
const back = document.getElementById('back'), box = document.getElementById('box'), hole = document.getElementById('hole')
const t0 = performance.now()
let frames = 0
function frame(now) {
  frames++
  /* Moving for MOVE seconds, then still; folded from FOLD to UNFOLD. */
  const t = Math.min((now - t0) / 1000, MOVE)
  const x = 100 + 120 * Math.sin(t * 2.1), y = 80 + 60 * Math.cos(t * 1.7)
  box.style.left = x + 'px'; box.style.top = y + 'px'
  const at = (now - t0) / 1000
  const folded = at > FOLD && at < UNFOLD
  box.classList.toggle('folded', folded)
  const r = hole.getBoundingClientRect()
  const W = innerWidth, H = innerHeight
  back.style.clipPath = r.height > 0
    ? `polygon(evenodd, 0 0, ${W}px 0, ${W}px ${H}px, 0 ${H}px, 0 0, ${r.left}px ${r.top}px, ${r.left}px ${r.bottom}px, ${r.right}px ${r.bottom}px, ${r.right}px ${r.top}px, ${r.left}px ${r.top}px)`
    : 'none'
  window.webkit.messageHandlers.hole.postMessage({ x: r.left, y: r.top, w: r.width, h: r.height, f: frames })
  requestAnimationFrame(frame)
}
requestAnimationFrame(frame)
</script></body></html>
"""

// MARK: The texture: an IOSurface Metal draws into, three of them in turn.

final class Surfaces {
  let device: MTLDevice
  let queue: MTLCommandQueue
  let pipeline: MTLComputePipelineState
  var surfaces: [IOSurface] = []
  var textures: [MTLTexture] = []
  var index = 0
  var frame: UInt32 = 0
  var gpuMs: [Double] = []

  init?(width: Int, height: Int) {
    guard let device = MTLCreateSystemDefaultDevice(), let queue = device.makeCommandQueue() else { return nil }
    self.device = device
    self.queue = queue
    // Bands that scroll, like a page being scrolled: in magenta and cyan, colours the page itself never draws.
    let source = """
    #include <metal_stdlib>
    using namespace metal;
    kernel void paint(texture2d<float, access::write> out [[texture(0)]], constant uint &frame [[buffer(0)]], uint2 p [[thread_position_in_grid]]) {
      if (p.x >= out.get_width() || p.y >= out.get_height()) return;
      uint band = ((p.y + frame * 6) / 24) % 2;
      float4 c = band == 0 ? float4(1.0, 0.0, 1.0, 1.0) : float4(0.0, 1.0, 1.0, 1.0);
      out.write(c, p);
    }
    """
    guard let library = try? device.makeLibrary(source: source, options: nil),
          let fn = library.makeFunction(name: "paint"),
          let pipeline = try? device.makeComputePipelineState(function: fn) else { return nil }
    self.pipeline = pipeline
    for _ in 0..<3 {
      let props: [IOSurfacePropertyKey: Any] = [.width: width, .height: height, .bytesPerElement: 4, .pixelFormat: 0x42475241 /* 'BGRA' */]
      guard let s = IOSurface(properties: props) else { return nil }
      let d = MTLTextureDescriptor.texture2DDescriptor(pixelFormat: .bgra8Unorm, width: width, height: height, mipmapped: false)
      d.usage = [.shaderWrite, .shaderRead]
      d.storageMode = .shared
      guard let t = device.makeTexture(descriptor: d, iosurface: unsafeBitCast(s, to: IOSurfaceRef.self), plane: 0) else { return nil }
      surfaces.append(s)
      textures.append(t)
    }
  }

  /// Draw the next picture, and hand its surface over once the GPU is done with it.
  func next(_ done: @escaping (IOSurface) -> Void) {
    index = (index + 1) % 3
    frame += 1
    let t = textures[index], s = surfaces[index]
    guard let cb = queue.makeCommandBuffer(), let enc = cb.makeComputeCommandEncoder() else { return }
    enc.setComputePipelineState(pipeline)
    enc.setTexture(t, index: 0)
    var f = frame
    enc.setBytes(&f, length: 4, index: 0)
    let tg = MTLSize(width: 16, height: 16, depth: 1)
    enc.dispatchThreadgroups(MTLSize(width: (t.width + 15) / 16, height: (t.height + 15) / 16, depth: 1), threadsPerThreadgroup: tg)
    enc.endEncoding()
    cb.addCompletedHandler { [weak self] cb in
      let ms = (cb.gpuEndTime - cb.gpuStartTime) * 1000
      DispatchQueue.main.async {
        self?.gpuMs.append(ms)
        done(s)
      }
    }
    cb.commit()
  }
}

// MARK: The window.

final class Probe: NSObject, NSApplicationDelegate, WKScriptMessageHandler {
  var window: NSWindow!
  var web: WKWebView!
  let layer = CALayer()
  var surfaces: Surfaces?
  var presented: [CFTimeInterval] = []
  var holeMessages = 0
  var lastHole: CGRect = .zero
  var link: CADisplayLink?
  var captures: [[String: Any]] = []
  var started = CACurrentMediaTime()
  var cpu0 = (me: 0.0, webkit: 0.0)

  func applicationDidFinishLaunching(_ note: Notification) {
    window = NSWindow(contentRect: NSRect(origin: NSPoint(x: 60, y: 60), size: WIN), styleMask: [.titled], backing: .buffered, defer: false)
    window.title = "c3 composite probe"
    window.backgroundColor = .black
    let root = NSView(frame: NSRect(origin: .zero, size: WIN))
    root.wantsLayer = true
    root.layer?.backgroundColor = NSColor.black.cgColor
    window.contentView = root

    // The texture's layer, below the webview. Frames are set without animation: a layer that eases to its new
    // place would trail the hole.
    layer.anchorPoint = .zero
    layer.isHidden = true
    layer.contentsGravity = .resize
    root.layer?.addSublayer(layer)
    if mode == "surface" {
      surfaces = Surfaces(width: Int(560 * 2), height: Int(360 * 2))
      if surfaces == nil { print("no Metal: the texture cannot be made"); }
    }

    let config = WKWebViewConfiguration()
    config.userContentController.add(self, name: "hole")
    web = WKWebView(frame: root.bounds, configuration: config)
    web.setValue(false, forKey: "drawsBackground")
    web.autoresizingMask = [.width, .height]
    root.addSubview(web)
    web.loadHTMLString(PAGE.replacingOccurrences(of: "MOVE", with: "4").replacingOccurrences(of: "UNFOLD", with: "7").replacingOccurrences(of: "FOLD", with: "6"), baseURL: nil)

    window.makeKeyAndOrderFront(nil)
    NSApp.activate(ignoringOtherApps: true)

    cpu0 = (processorSeconds(), webkitSeconds())
    started = CACurrentMediaTime()
    let link = root.displayLink(target: self, selector: #selector(tick(_:)))
    link.add(to: .main, forMode: .common)
    self.link = link
    if let dir = captureDir {
      for (i, at) in [0.9, 1.3, 1.7, 2.1, 2.5, 2.9, 3.3, 3.7, 5.0, 6.5, 7.6].enumerated() {
        DispatchQueue.main.asyncAfter(deadline: .now() + at) { self.capture(dir: dir, n: i) }
      }
    }
    DispatchQueue.main.asyncAfter(deadline: .now() + seconds) { self.finish() }
  }

  /// The page says where the hole is: the layer goes there, in the same transaction, without animation.
  func userContentController(_ c: WKUserContentController, didReceive message: WKScriptMessage) {
    guard let d = message.body as? [String: Any], let x = d["x"] as? Double, let y = d["y"] as? Double,
          let w = d["w"] as? Double, let h = d["h"] as? Double else { return }
    holeMessages += 1
    // CSS pixels from the top left; the layer's parent is not flipped, so y counts from the bottom.
    let r = CGRect(x: x, y: Double(WIN.height) - y - h, width: w, height: h)
    lastHole = r
    if delayFrames > 0 {
      DispatchQueue.main.asyncAfter(deadline: .now() + Double(delayFrames) / 60) { self.place(r) }
    } else {
      place(r)
    }
  }

  func place(_ r: CGRect) {
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    layer.frame = r
    layer.isHidden = r.height < 1 || surfaces == nil
    CATransaction.commit()
  }

  @objc func tick(_ link: CADisplayLink) {
    guard let surfaces else { return }
    surfaces.next { s in
      CATransaction.begin()
      CATransaction.setDisableActions(true)
      self.layer.contents = s
      CATransaction.commit()
      self.presented.append(CACurrentMediaTime())
    }
  }

  /// A capture of this window, and how well the texture fits the hole in it: inside the hole should be texture
  /// (magenta or cyan), just outside it the green border or the canvas — never texture (overhang) and never black
  /// (a gap the texture should have covered).
  func capture(dir: String, n: Int) {
    let path = "\(dir)/capture-\(n).png"
    let hole = lastHole
    let p = Process()
    p.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture")
    p.arguments = ["-x", "-o", "-l", String(window.windowNumber), path]
    try? p.run()
    p.waitUntilExit()
    guard let img = NSImage(contentsOfFile: path), let cg = img.cgImage(forProposedRect: nil, context: nil, hints: nil) else {
      captures.append(["n": n, "error": "no capture (screen recording not allowed?)"])
      return
    }
    let rep = NSBitmapImageRep(cgImage: cg)
    // The capture includes the title bar: find the scale and the content's top from the image's size.
    let scale = Double(cg.width) / Double(WIN.width)
    let contentTop = Double(cg.height) - Double(WIN.height) * scale
    func at(_ x: Double, _ yFromTop: Double) -> NSColor? {
      rep.colorAt(x: Int(x * scale), y: Int(contentTop + yFromTop * scale))
    }
    func kind(_ c: NSColor?) -> String {
      guard let c = c?.usingColorSpace(.deviceRGB) else { return "none" }
      let r = c.redComponent, g = c.greenComponent, b = c.blueComponent
      if r > 0.8 && g < 0.3 && b > 0.8 { return "texture" }
      if r < 0.3 && g > 0.8 && b > 0.8 { return "texture" }
      if r < 0.25 && g < 0.25 && b < 0.25 { return "black" }
      if r > 0.9 && g > 0.9 && b < 0.3 { return "menu" }
      return "page"
    }
    // The hole in CSS pixels from the top, as the page last said.
    let top = Double(WIN.height) - Double(hole.maxY), left = Double(hole.minX), holeW = Double(hole.width), holeH = Double(hole.height)
    // Where the texture actually is: its first and last columns on the hole's middle row, its first and last rows
    // on the hole's middle column, scanned 30 px either side. The offsets from the hole are what a person sees as
    // a sliver of page, or of nothing, at the container's edge.
    func firstTexture(_ along: [Double], _ point: (Double) -> (Double, Double)) -> Double? {
      along.first { let (x, y) = point($0); return kind(at(x, y)) == "texture" }
    }
    let midY = top + holeH / 2, midX = left + holeW / 2
    let xs = stride(from: left - 30, through: left + holeW + 30, by: 0.5).map { $0 }
    let ys = stride(from: top - 30, through: top + holeH + 30, by: 0.5).map { $0 }
    let l = firstTexture(xs) { ($0, midY) }, r = firstTexture(xs.reversed()) { ($0, midY) }
    let t = firstTexture(ys) { (midX, $0) }, b = firstTexture(ys.reversed()) { (midX, $0) }
    func off(_ v: Double?, _ want: Double) -> Any { v.map { (($0 - want) * 2).rounded() / 2 } ?? "none" }
    // What a person sees: between the container's drawn border (green) and the texture, pixels of neither — the
    // window showing through where the layer has not arrived. Walked out from each edge of the texture, in steps of
    // half a CSS pixel, until the border.
    func gap(from start: Double?, step: Double, _ point: (Double) -> (Double, Double)) -> Any {
      guard let start else { return "no texture" }
      var v = start, n = 0.0
      while n < 80 {
        v += step
        let k = kind(at(point(v).0, point(v).1))
        if k == "page" { break }  // the green border (or the header)
        if k == "texture" { continue }
        n += abs(step)
      }
      return n
    }
    let gaps: [String: Any] = holeH > 0 ? [
      "left": gap(from: l, step: -0.5) { ($0, midY) }, "right": gap(from: r, step: 0.5) { ($0, midY) },
      "top": gap(from: t, step: -0.5) { (midX, $0) }, "bottom": gap(from: b, step: 0.5) { (midX, $0) },
    ] : [:]
    // Texture anywhere on a coarse grid of the whole window, outside the hole: what shows where it must not.
    var stray = 0, grid = 0
    for gy in stride(from: 5.0, to: Double(WIN.height), by: 10) {
      for gx in stride(from: 5.0, to: Double(WIN.width), by: 10) {
        let inHole = holeH > 0 && gx > left - 4 && gx < left + holeW + 4 && gy > top - 4 && gy < top + holeH + 4
        if inHole { continue }
        grid += 1
        if kind(at(gx, gy)) == "texture" { stray += 1 }
      }
    }
    // The menu is at 180,40 in the box (offset by the 3 px border and 28 px header) and must cover the texture.
    let menu = holeH > 0 ? kind(at(left + 180 + 100 - 3, top + 40 + 70 - 28 - 3)) : "folded"
    captures.append(["n": n, "hole": [left, top, holeW, holeH],
                     "gapPx": gaps, "edgeOffsetPx": holeH > 0 ? ["left": off(l, left), "right": off(r, left + holeW - 0.5), "top": off(t, top), "bottom": off(b, top + holeH - 0.5)] : [:],
                     "texturePointsOutsideHole": stray, "gridPoints": grid, "menuCentre": menu])
  }

  func finish() {
    let span = CACurrentMediaTime() - started
    let gaps = zip(presented.dropFirst(), presented).map { ($0 - $1) * 1000 }
    let sortedGaps = gaps.sorted()
    let gpu = (surfaces?.gpuMs ?? []).sorted()
    let out: [String: Any] = [
      "mode": mode,
      "delayFrames": delayFrames,
      "seconds": span,
      "texturesPresented": presented.count,
      "texturesPerSecond": Double(presented.count) / span,
      "worstGapMs": sortedGaps.last ?? 0,
      "p95GapMs": sortedGaps.isEmpty ? 0 : sortedGaps[Int(Double(sortedGaps.count - 1) * 0.95)],
      "gpuMedianMs": gpu.isEmpty ? 0 : gpu[gpu.count / 2],
      "holeMessagesPerSecond": Double(holeMessages) / span,
      "processorCores": (processorSeconds() - cpu0.me) / span,
      "webkitCores": (webkitSeconds() - cpu0.webkit) / span,
      "metal": surfaces != nil ? (surfaces!.device.name) : "none",
      "captures": captures,
    ]
    let data = try! JSONSerialization.data(withJSONObject: out, options: [.prettyPrinted, .sortedKeys])
    FileManager.default.createFile(atPath: outPath, contents: data)
    print(String(data: data, encoding: .utf8)!)
    NSApp.terminate(nil)
  }
}

/// This process's processor time, user and system, in seconds.
func processorSeconds() -> Double {
  var u = rusage()
  getrusage(RUSAGE_SELF, &u)
  return Double(u.ru_utime.tv_sec) + Double(u.ru_utime.tv_usec) / 1e6 + Double(u.ru_stime.tv_sec) + Double(u.ru_stime.tv_usec) / 1e6
}

/// WebKit's own processes (the page's WebContent, GPU and networking), their processor time in seconds.
func webkitSeconds() -> Double {
  let p = Process()
  p.executableURL = URL(fileURLWithPath: "/bin/ps")
  p.arguments = ["-A", "-o", "time=,comm="]
  let pipe = Pipe()
  p.standardOutput = pipe
  try? p.run()
  p.waitUntilExit()
  let text = String(data: pipe.fileHandleForReading.readDataToEndOfFile(), encoding: .utf8) ?? ""
  var total = 0.0
  for line in text.split(separator: "\n") where line.contains("com.apple.WebKit") {
    let t = line.trimmingCharacters(in: .whitespaces).split(separator: " ", maxSplits: 1)[0]
    // [[hh:]mm:]ss.cc
    var secs = 0.0
    for part in t.split(separator: ":") { secs = secs * 60 + (Double(part) ?? 0) }
    total += secs
  }
  return total
}

let app = NSApplication.shared
app.setActivationPolicy(.regular)
let probe = Probe()
app.delegate = probe
app.run()
