// What only a program with a main loop hears from macOS. The host has none, so it is told.
import AppKit
import Carbon

final class Facts: NSObject {
    var send: (String) -> Void = { _ in }
    private var last: [String] = []

    override init() {
        super.init()
        NotificationCenter.default.addObserver(
            forName: NSApplication.didChangeScreenParametersNotification, object: nil, queue: .main
        ) { [weak self] _ in self?.tell() }
        // Otherwise macOS keeps it back from an app that is not in front.
        DistributedNotificationCenter.default().addObserver(
            self, selector: #selector(changed),
            name: NSNotification.Name(kTISNotifySelectedKeyboardInputSourceChanged as String),
            object: nil, suspensionBehavior: .deliverImmediately)
    }
    @objc private func changed() { tell() }
    /// Sends what changed. A host that just started knows nothing yet.
    func tell(all: Bool = false) {
        let now = [displays(), keys()]
        for line in now where all || !last.contains(line) { send(line) }
        last = now
    }
    /// What the keys beside the left Shift and beside the 1 type, as Unicode numbers; 0 for nothing.
    private func keys() -> String {
        var typed = [UniChar](repeating: 0, count: 2)
        if let source = TISCopyCurrentKeyboardLayoutInputSource()?.takeRetainedValue(),
           let property = TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData) {
            let layout = Unmanaged<CFData>.fromOpaque(property).takeUnretainedValue() as Data
            typed = [kVK_ANSI_Grave, kVK_ISO_Section].map { key in
                var dead: UInt32 = 0, length = 0
                var text = [UniChar](repeating: 0, count: 4)
                _ = layout.withUnsafeBytes {
                    UCKeyTranslate($0.bindMemory(to: UCKeyboardLayout.self).baseAddress!, UInt16(key),
                                   UInt16(kUCKeyActionDown), 0, UInt32(LMGetKbdType()),
                                   OptionBits(kUCKeyTranslateNoDeadKeysMask), &dead, text.count, &length, &text)
                }
                return length > 0 ? text[0] : 0
            }
        }
        return "keys \(typed[0]) \(typed[1])"
    }
    private func displays() -> String {
        let key = NSDeviceDescriptionKey("NSScreenNumber")
        return (["displays"] + NSScreen.screens.compactMap { screen in
            guard let id = screen.deviceDescription[key] as? NSNumber else { return nil }
            return "\(id)=\(screen.maximumPotentialExtendedDynamicRangeColorComponentValue)"
        }).joined(separator: " ")
    }
}
