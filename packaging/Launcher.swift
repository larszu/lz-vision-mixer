import AppKit

// Menu bar starter: runs the engine (GStreamer inside the app), opens the web UI in the browser
// and starts LZ Vision Mixer Graphics when it is installed.
final class Launcher: NSObject, NSApplicationDelegate {
    private let process = Process()
    private var item: NSStatusItem!
    private var stopping = false
    private var started = false
    private let errors = Pipe()
    private var portBusy = false
    private var missingLibrary = false

    func applicationDidFinishLaunching(_ notification: Notification) {
        let me = NSRunningApplication.current
        let others = NSRunningApplication.runningApplications(withBundleIdentifier: Bundle.main.bundleIdentifier!)
            .filter { $0.processIdentifier != me.processIdentifier && !$0.isTerminated }
        if !others.isEmpty { showUI(); NSApp.terminate(nil); return }
        launch()
    }

    private func graphicsApp() -> URL? {
        let candidates = [URL(fileURLWithPath: "/Applications/LZ Vision Mixer Graphics.app"),
                          FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Applications/LZ Vision Mixer Graphics.app")]
        return candidates.first { FileManager.default.fileExists(atPath: $0.path) }
    }

    private func launch() {
        item = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
        item.button?.title = "LZ Vision Mixer"
        let menu = NSMenu()
        menu.addItem(withTitle: "Open web UI", action: #selector(showUI), keyEquivalent: "o").target = self
        menu.addItem(withTitle: "Quit LZ Vision Mixer", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
        item.menu = menu
        process.executableURL = Bundle.main.executableURL!.deletingLastPathComponent().appendingPathComponent("lz-vision-mixer")
        var arguments = ["--open"]
        if let graphics = graphicsApp() { arguments += ["--renderer", graphics.path] }
        process.arguments = arguments
        // The engine sets up the GStreamer paths inside the app itself; nothing from Homebrew may leak in.
        var environment = ProcessInfo.processInfo.environment
        for key in environment.keys where key.hasPrefix("DYLD_") || key.hasPrefix("GST_") { environment.removeValue(forKey: key) }
        process.environment = environment
        process.standardError = errors
        errors.fileHandleForReading.readabilityHandler = { handle in
            let bytes = handle.availableData
            if bytes.isEmpty { handle.readabilityHandler = nil; return }
            let message = String(decoding: bytes, as: UTF8.self)
            let busy = message.contains("cannot listen on")
            let missing = message.contains("Library not loaded")
            DispatchQueue.main.async {
                self.portBusy = self.portBusy || busy
                self.missingLibrary = self.missingLibrary || missing
            }
        }
        process.terminationHandler = { task in
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.2) {
                guard !self.stopping else { return }
                // Exit 0: the engine was already running and opened its web UI.
                if task.terminationStatus == 0 { NSApp.terminate(nil); return }
                if self.portBusy {
                    self.failed("Port 4195 is in use by another program.")
                } else if self.missingLibrary {
                    self.failed("A library inside the app is missing or damaged. Drag LZ Vision Mixer from the disk image to Applications again.")
                } else {
                    self.failed("The engine stopped (code \(task.terminationStatus)). For details, run “\(self.process.executableURL!.path)” in Terminal.")
                }
            }
        }
        do { try process.run(); started = true }
        catch { failed(error.localizedDescription) }
    }

    private func failed(_ reason: String) {
        let alert = NSAlert()
        alert.messageText = "LZ Vision Mixer could not start"
        alert.informativeText = reason
        alert.runModal()
        NSApp.terminate(nil)
    }

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        if started && process.isRunning { showUI() }
        return true
    }

    @objc private func showUI() {
        NSWorkspace.shared.open(URL(string: "http://127.0.0.1:4195/")!)
    }

    func applicationWillTerminate(_ notification: Notification) {
        stopping = true
        if started && process.isRunning {
            process.interrupt()
            let deadline = Date().addingTimeInterval(5)
            while process.isRunning && Date() < deadline { usleep(50_000) }
            if process.isRunning { process.terminate() }
        }
    }
}

let app = NSApplication.shared
let launcher = Launcher()
app.delegate = launcher
app.run()
