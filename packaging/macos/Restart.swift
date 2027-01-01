// A restart needs a new process, not exec. The menu bar of macOS 27 knows an app by its process ID
// and refuses the icon of one that replaced itself, so the host ran on without a menu.
import AppKit

func relaunch(_ app: URL, done: @escaping (Error?) -> Void) {
    let options = NSWorkspace.OpenConfiguration()
    options.arguments = ["--background"]
    options.activates = false
    options.addsToRecentItems = false
    options.createsNewApplicationInstance = true
    NSWorkspace.shared.openApplication(at: app, configuration: options) { _, error in
        DispatchQueue.main.async { done(error) }
    }
}
