// Only a local click requests access. A fresh process sees changes to a cached grant.
import AppKit

enum Permission: String, CaseIterable {
    case screen = "Privacy_ScreenCapture"
    case control = "Privacy_Accessibility"
    case notices = "Notifications"

    func alert() -> NSAlert {
        let alert = NSAlert()
        switch self {
        case .screen:
            alert.messageText = "Share your Mac’s screen and sound?"
            alert.informativeText = """
            Only devices you pair can receive a stream. Screen Recording lets them see the whole desktop, including notifications, and hear system audio. Without it you can set up Rubylight and pair devices, but can’t stream.

            In Privacy & Security, turn on Rubylight under Screen & System Audio Recording. You can turn it off there anytime. If it’s missing, drag it from Finder into the list.
            """
            alert.addButton(withTitle: "Open Screen Recording")
            alert.addButton(withTitle: "Set up later")
        case .control:
            alert.messageText = "Control your Mac from a paired device?"
            alert.informativeText = """
            Accessibility lets paired devices send keyboard and mouse input. They can open apps and change files just as you can. Choose Watch only to stream the picture and sound without granting access.

            In Privacy & Security → Accessibility, turn on Rubylight. If it’s missing, drag it from Finder into the list. Turn it off there anytime.
            """
            alert.addButton(withTitle: "Open Accessibility")
            alert.addButton(withTitle: "Watch only")
        case .notices:
            alert.messageText = "Show pairing requests and problems?"
            alert.informativeText = """
            Notifications let you know when a device wants to pair or the host needs attention. You can still check the console without them. Change this anytime in System Settings → Notifications → Rubylight.
            """
            alert.addButton(withTitle: "Allow notifications")
            alert.addButton(withTitle: "Not now")
        }
        alert.accessoryView = NSView(frame: NSRect(x: 0, y: 0, width: 400, height: 1))
        return alert
    }
}

/// macOS answers a running program with what held when it started, so a new one asks.
func allowed(_ permission: Permission, by program: URL, _ answer: @escaping (Bool) -> Void) {
    let probe = Process()
    probe.executableURL = program
    probe.arguments = ["--preflight", permission.rawValue]
    probe.terminationHandler = { process in
        let yes = process.terminationReason == .exit && process.terminationStatus == 0
        DispatchQueue.main.async { answer(yes) }
    }
    do { try probe.run() } catch {
        answer(held(permission))
    }
}

/// What this program was allowed when it started.
func held(_ permission: Permission) -> Bool {
    permission == .screen ? CGPreflightScreenCaptureAccess() : CGPreflightPostEventAccess()
}

/// Goes through the permissions one after the other and asks for those that are missing. One that
/// is new works only after a restart, so `done` hears of it once, at the end.
struct Review {
    let held: (Permission) -> Bool
    let allowed: (Permission, @escaping (Bool) -> Void) -> Void
    /// Answers whether the player allowed it.
    let ask: (Permission, @escaping (Bool) -> Void) -> Void

    func run(_ wanted: [Permission], new: Bool = false, asked: Bool = false, declined: Bool = false,
             _ done: @escaping (_ new: Bool, _ asked: Bool) -> Void) {
        guard let permission = wanted.first else { return done(new, asked) }
        let rest = Array(wanted.dropFirst())
        allowed(permission) { yes in
            if yes { return run(rest, new: new || !held(permission), asked: asked, declined: declined, done) }
            // Who set one up for later is not asked for the next.
            if declined { return run(rest, new: new, asked: asked, declined: true, done) }
            ask(permission) { run(rest, new: new || $0, asked: true, declined: !$0, done) }
        }
    }
}

extension Menu {
    func permissions(first: Bool = false) {
        checking?.invalidate()
        let review = Review(held: held, allowed: { allowed($0, by: executable, $1) }, ask: ask)
        review.run(inputEnabled ? [.screen, .control] : [.screen]) { new, asked in
            if new { return self.send("restart") }
            guard !first, !asked else { return }
            NSWorkspace.shared.open(URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy")!)
        }
    }

    private func ask(_ permission: Permission, _ answer: @escaping (Bool) -> Void) {
        NSApp.activate(ignoringOtherApps: true)
        guard permission.alert().runModal() == .alertFirstButtonReturn else { return answer(false) }
        if permission == .screen { _ = CGRequestScreenCaptureAccess() }
        else { _ = CGRequestPostEventAccess() }
        NSWorkspace.shared.activateFileViewerSelecting([bundle.bundleURL])
        let pane = "x-apple.systempreferences:com.apple.preference.security?" + permission.rawValue
        NSWorkspace.shared.open(URL(string: pane)!)
        let deadline = Date().addingTimeInterval(300)
        checking = Timer.scheduledTimer(withTimeInterval: 3, repeats: true) { timer in
            guard Date() < deadline else { timer.invalidate(); return answer(false) }
            allowed(permission, by: executable) { yes in
                guard yes, timer.isValid else { return }
                timer.invalidate()
                answer(true)
            }
        }
    }
}
