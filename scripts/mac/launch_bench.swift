// launch-bench.sh's body: see there. Starts a program, then watches the window list and (when this terminal may
// record the screen) the window's own pixels until they show something.
import AppKit

struct Bad: Error { let text: String }
func fail(_ s: String) -> Never { FileHandle.standardError.write(Data("launch-bench: \(s)\n".utf8)); exit(1) }
func now() -> Double { ProcessInfo.processInfo.systemUptime * 1000 }

var exe = "", file: String? = nil, app: String? = nil, runs = 7, timeout = 15000.0
var i = 1
let argv = CommandLine.arguments
while i < argv.count {
    func value() -> String { i += 1; return i < argv.count ? argv[i] : "" }
    switch argv[i] {
    case "--exe": exe = value()
    case "--file": file = value()
    case "--app": app = value()
    case "--runs": runs = Int(value()) ?? 7
    case "--timeout-ms": timeout = Double(value()) ?? 15000
    default: fail("unknown option \(argv[i]) (see the top of scripts/launch-bench.sh)")
    }
    i += 1
}

// Not in the macOS 15+ SDK, still in the system: one window's pixels, whatever covers it. nil = gone here too.
typealias WindowImage = @convention(c) (CGRect, UInt32, UInt32, UInt32) -> Unmanaged<CGImage>?
let grab: WindowImage? = CGPreflightScreenCaptureAccess()
    ? dlsym(UnsafeMutableRawPointer(bitPattern: -2), "CGWindowListCreateImage").map { unsafeBitCast($0, to: WindowImage.self) }
    : nil

/// The program's first window on screen that is a real one.
func window(_ pid: pid_t) -> UInt32? {
    let all = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] ?? []
    for w in all where w[kCGWindowOwnerPID as String] as? pid_t == pid && (w[kCGWindowAlpha as String] as? Double ?? 0) > 0 {
        let b = CGRect(dictionaryRepresentation: w[kCGWindowBounds as String] as! CFDictionary) ?? .zero
        if b.width > 200 && b.height > 150 { return w[kCGWindowNumber as String] as? UInt32 }
    }
    return nil
}

/// How much the brightness varies over the middle of the window (`whole`: over all of it).
func variance(_ id: UInt32, whole: Bool) -> Double {
    guard let img = grab?(.null, 1 << 3 /* that window only */, id, 1 << 0 | 1 << 4 /* no shadow, 1x */)?.takeRetainedValue() else { return 0 }
    let (w, h) = (64, 48)
    var px = [UInt8](repeating: 0, count: w * h)
    guard let c = CGContext(data: &px, width: w, height: h, bitsPerComponent: 8, bytesPerRow: w, space: CGColorSpaceCreateDeviceGray(), bitmapInfo: 0) else { return 0 }
    c.interpolationQuality = .none
    let k = whole ? 1.0 : 2.0
    c.draw(img, in: CGRect(x: -Double(w) * (k - 1) / 2, y: -Double(h) * (k - 1) / 2, width: Double(w) * k, height: Double(h) * k))
    let v = px.map(Double.init), m = v.reduce(0, +) / Double(v.count)
    return (v.map { ($0 - m) * ($0 - m) }.reduce(0, +) / Double(v.count)).squareRoot()
}

let scratch = NSTemporaryDirectory() + "se-launch-bench"
try? FileManager.default.createDirectory(atPath: scratch, withIntermediateDirectories: true)
var target: URL? = nil
if let app {
    guard let u = NSWorkspace.shared.urlForApplication(withBundleIdentifier: app) else { fail("no app \(app)") }
    if !NSRunningApplication.runningApplications(withBundleIdentifier: app).isEmpty { fail("\(u.lastPathComponent) is already running: quit it first (the file would open in your window)") }
    target = u
} else if !FileManager.default.isExecutableFile(atPath: exe) {
    fail("no program at \(exe)")
}
// the picture is up when the middle varies this much (testsrc2: ~60; black: ~0); without a file, when anything is drawn
let whole = file == nil, enough = file == nil ? 6.0 : 25.0

func start() throws -> (pid_t, () -> Void) {
    if let target {
        let c = NSWorkspace.OpenConfiguration()
        c.activates = false
        c.addsToRecentItems = false
        var got: NSRunningApplication?, error: Error?, done = false
        let then: (NSRunningApplication?, Error?) -> Void = { a, e in DispatchQueue.main.async { got = a; error = e; done = true } }
        if let file { NSWorkspace.shared.open([URL(fileURLWithPath: file)], withApplicationAt: target, configuration: c, completionHandler: then) }
        else { NSWorkspace.shared.openApplication(at: target, configuration: c, completionHandler: then) }
        while !done { RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.002)) }
        guard let got else { throw Bad(text: "\(error?.localizedDescription ?? "it did not start")") }
        return (got.processIdentifier, { got.forceTerminate() })
    }
    let p = Process()
    p.executableURL = URL(fileURLWithPath: exe)
    p.arguments = file.map { [$0] } ?? []
    var env = ProcessInfo.processInfo.environment
    env["APPDATA"] = scratch + "/appdata"
    env["LOCALAPPDATA"] = scratch + "/localappdata"
    env["SE_BACKGROUND"] = "1"
    env["SE_QUIET"] = "1"
    p.environment = env
    p.standardOutput = FileHandle.nullDevice
    p.standardError = FileHandle.nullDevice
    try p.run()
    return (p.processIdentifier, { kill(p.processIdentifier, SIGKILL); p.waitUntilExit() })
}

var shown: [Double] = [], painted: [Double] = []
print("run  window_ms  first_paint_ms")
for run in 0...runs { // run 0 warms the file cache and is not counted
    let t = now()
    let (pid, stop): (pid_t, () -> Void)
    do { (pid, stop) = try start() } catch { fail("\((error as? Bad)?.text ?? error.localizedDescription)") }
    var w: Double?, p: Double?
    while now() - t < timeout {
        if let id = window(pid) {
            if w == nil { w = now() - t }
            if grab == nil { break }
            if variance(id, whole: whole) >= enough { p = now() - t; break }
        }
        usleep(2000)
    }
    stop()
    usleep(700_000)
    if run == 0 { continue }
    if let w { shown.append(w) }
    if let p { painted.append(p) }
    print(String(format: "%3d  %9@  %14@", run, w.map { String(format: "%.0f", $0) } ?? "-", p.map { String(format: "%.0f", $0) } ?? "-"))
}
func median(_ v: [Double]) -> String { v.isEmpty ? "-" : String(format: "%.0f", v.sorted()[v.count / 2]) }
print("""

app                    \(target?.lastPathComponent ?? URL(fileURLWithPath: exe).lastPathComponent)
file                   \(file.map { URL(fileURLWithPath: $0).lastPathComponent } ?? "(none)")
runs                   \(runs)
median_window_ms       \(median(shown))
median_first_paint_ms  \(median(painted))
timeouts               \(grab == nil ? runs - shown.count : runs - painted.count)
""")
if grab == nil {
    print("No first paint: this terminal may not record the screen (System Settings > Privacy & Security). SE_BENCH_FIRST_FRAME=<file> makes the app itself write it.")
}
