"""Portable checks of the release plan. Run without Xcode or a signing identity."""
from pathlib import Path
import plistlib
import subprocess
import sys
import tempfile
import time
import unittest
import uuid
from unittest.mock import patch

import package


class MacPackage(unittest.TestCase):
    def test_bundle_identity_and_version(self):
        info = package.info("8.2.1-rc.2")
        self.assertEqual(info["CFBundleVersion"], "8.2.1")
        self.assertEqual(info["CFBundleShortVersionString"], "8.2.1-rc.2")
        self.assertEqual(info["CFBundleIdentifier"], "io.github.ramazankara.rubylight")
        self.assertEqual(info["LSMinimumSystemVersion"], "13.0")
        self.assertTrue(info["LSUIElement"])
        for bad in ("v8.2.1", "../8.2.1", "8"):
            with self.assertRaises(ValueError):
                package.info(bad)

    @unittest.skipUnless(sys.platform == "darwin", "requires Swift on macOS")
    def test_login_opens_installed_bundle_in_background(self):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            main = root / "main.swift"
            main.write_text("""
import Foundation
func command(_ executable: String, _ arguments: [String]) throws {}
let home = URL(fileURLWithPath: CommandLine.arguments[1])
let item = LoginItem(label: "test.login", app: home.appendingPathComponent("My Host.app"), home: home)
try item.register()
precondition(item.enabled)
let data = try Data(contentsOf: item.plist)
try item.unregister()
precondition(!item.enabled)
FileHandle.standardOutput.write(data)
""")
            binary = root / "login"
            subprocess.run(["xcrun", "swiftc", Path(__file__).with_name("Login.swift"),
                            main, "-o", binary], check=True)
            job = plistlib.loads(subprocess.check_output([binary, root]))
            self.assertTrue(job["RunAtLoad"])
            self.assertEqual(job["ProgramArguments"],
                             ["/usr/bin/open", "-gn", str(root / "My Host.app"), "--args", "--background"])

    @unittest.skipUnless(sys.platform == "darwin", "requires Swift on macOS")
    def test_install_paths_backup_rotation_and_crash_limit(self):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work).resolve()
            main = root / "main.swift"
            main.write_text("""
import Foundation
let mounted = URL(fileURLWithPath: "/Volumes/Rubylight/Rubylight.app")
precondition(needsInstallation(mounted, readOnly: { _ in true }))
precondition(!needsInstallation(mounted, readOnly: { _ in false }))
let translocated = "/private/var/folders/x/AppTranslocation/UUID/d/Rubylight.app"
precondition(needsInstallation(URL(fileURLWithPath: translocated), readOnly: { _ in false }))
precondition(!needsInstallation(URL(fileURLWithPath: "/Applications/Rubylight.app"), readOnly: { _ in true }))
precondition(!onReadOnlyVolume(FileManager.default.temporaryDirectory))
var history = CrashHistory()
let now = Date()
for t in [0.0, 20, 60] { precondition(!history.shouldStop(at: now.addingTimeInterval(t))) }
precondition(history.shouldStop(at: now.addingTimeInterval(61)))

let root = URL(fileURLWithPath: CommandLine.arguments[1])
let mount = root.appendingPathComponent("test image")
for busy in [0, 2, 4, 5] {
    var calls = 0
    var pauses = 0
    detachUpdate(mount, run: { tool, args in
        precondition(tool == "/usr/bin/hdiutil")
        precondition(args == (calls < 4 ? ["detach", mount.path] : ["detach", "-force", mount.path]))
        calls += 1
        if calls <= busy { throw Failure("busy") }
    }, pause: { pauses += 1 })
    precondition(calls == min(5, busy + 1) && pauses == min(3, busy))
}
try command("/usr/bin/true", [])
for (tool, args) in [("/usr/bin/false", []), ("/bin/sleep", ["30"])] {
    let began = Date()
    var failed = false
    do { try command(tool, args, limit: 1) } catch { failed = true }
    precondition(failed && Date().timeIntervalSince(began) < 5)
}
let app = root.appendingPathComponent("Rubylight.app")
let latest = root.appendingPathComponent(CommandLine.arguments[2])
keepLatest(latest, for: app, identifier: "test.host")
precondition(recoveryAdvice(for: app, identifier: "test.host").contains("Rubylight Previous"))
""")
            binary = root / "installation"
            subprocess.run(["xcrun", "swiftc", Path(__file__).with_name("Installation.swift"),
                            Path(__file__).with_name("Update.swift"), main, "-o", binary], check=True)

            def copy(name, identifier="test.host"):
                folder = root / name
                contents = folder / "Rubylight.app/Contents"
                contents.mkdir(parents=True)
                (contents / "Info.plist").write_bytes(plistlib.dumps({"CFBundleIdentifier": identifier}))
                return folder

            def legacy(identifier="test.host"):
                return copy("Rubylight Previous " + str(uuid.uuid4()).upper(), identifier)

            old = legacy()
            wrong = legacy("another.app")
            extra = legacy()
            (extra / "notes").touch()
            unrelated = copy("Rubylight Previous notes")
            link = root / ("Rubylight Previous " + str(uuid.uuid4()).upper())
            link.symlink_to(unrelated)
            plain = root / "Rubylight Previous"
            for version in ("one", "two"):
                latest = legacy()
                (latest / "Rubylight.app/version").write_text(version)
                subprocess.run([binary, root, latest.name], check=True)
                self.assertEqual((plain / "Rubylight.app/version").read_text(), version)
                self.assertFalse(latest.exists())
                self.assertFalse(old.exists())
                for folder in (wrong, extra, unrelated, link):
                    self.assertTrue((folder / "Rubylight.app/Contents/Info.plist").is_file())
            (plain / "notes").touch()
            latest = legacy()
            subprocess.run([binary, root, latest.name], check=True)
            self.assertTrue((plain / "notes").exists())
            self.assertTrue(latest.exists())

    @unittest.skipUnless(sys.platform == "darwin", "requires Swift on macOS")
    def test_restart_is_a_new_process(self):
        # The menu bar refuses the icon of an app that keeps its process ID over a restart (#498).
        with tempfile.TemporaryDirectory() as work:
            root = Path(work).resolve()
            contents = root / "Restart Test.app/Contents"
            (contents / "MacOS").mkdir(parents=True)
            (contents / "Info.plist").write_bytes(plistlib.dumps({
                "CFBundleExecutable": "test", "CFBundlePackageType": "APPL", "LSUIElement": True,
                "CFBundleIdentifier": f"io.github.ramazankara.rubylight.restart-{uuid.uuid4()}"}))
            main = root / "main.swift"
            main.write_text("""
import AppKit
let runs = Bundle.main.bundleURL.deletingLastPathComponent().appendingPathComponent("runs")
let earlier = (try? String(contentsOf: runs, encoding: .utf8)) ?? ""
let line = "\\(getpid()) \\(CommandLine.arguments.dropFirst().joined(separator: " "))\\n"
try (earlier + line).write(to: runs, atomically: true, encoding: .utf8)
if !earlier.isEmpty { exit(0) }
relaunch(Bundle.main.bundleURL) { error in exit(error == nil ? 0 : 1) }
RunLoop.main.run()
""")
            subprocess.run(["xcrun", "swiftc", Path(__file__).with_name("Restart.swift"), main,
                            "-o", contents / "MacOS/test"], check=True)
            subprocess.run(["codesign", "--force", "--sign", "-", contents.parent], check=True)
            subprocess.run(["open", "-gn", contents.parent, "--args", "first"], check=True)
            for _ in range(100):
                runs = (root / "runs").read_text().splitlines() if (root / "runs").exists() else []
                if len(runs) == 2:
                    break
                time.sleep(0.1)
            self.assertEqual([run.split()[1:] for run in runs], [["first"], ["--background"]])
            self.assertNotEqual(runs[0].split()[0], runs[1].split()[0])

    @unittest.skipUnless(sys.platform == "darwin", "requires Swift on macOS")
    def test_a_new_program_tells_what_is_allowed(self):
        # The menu app itself keeps the answer it got when it started.
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            program = root / "program"
            program.write_text('#!/bin/sh\n[ "$1 $2" = "--preflight Privacy_ScreenCapture" ]\n')
            program.chmod(0o755)
            main = root / "main.swift"
            main.write_text("""
import AppKit
final class Menu {
    var checking: Timer?
    var inputEnabled = true
    var send: (String) -> Void = { _ in }
}
let bundle = Bundle.main
let executable = URL(fileURLWithPath: CommandLine.arguments[1])
allowed(.screen, by: executable) { screen in
    allowed(.control, by: executable) { control in
        print(screen, control)
        exit(0)
    }
}
RunLoop.main.run()
""")
            binary = root / "test"
            subprocess.run(["xcrun", "swiftc", Path(__file__).with_name("Permissions.swift"), main, "-o", binary],
                           check=True)
            self.assertEqual(subprocess.check_output([binary, program], text=True), "true false\n")

    @unittest.skipUnless(sys.platform == "darwin", "requires Swift on macOS")
    def test_review_asks_for_all_and_restarts_once(self):
        # (allowed at the start, allowed now, what the player allows): what is asked, a restart
        cases = [("sc", "sc", ""), ("s", "sc", ""), ("c", "sc", ""), ("", "s", "c"), ("", "", "sc"),
                 ("", "s", ""), ("s", "s", ""), ("", "", ""), ("", "c", "")]
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            main = root / "main.swift"
            main.write_text("""
import AppKit
final class Menu {
    var checking: Timer?
    var inputEnabled = true
    var send: (String) -> Void = { _ in }
}
let bundle = Bundle.main
let executable = URL(fileURLWithPath: "/")
func has(_ letters: String, _ permission: Permission) -> Bool { letters.contains(permission == .screen ? "s" : "c") }
for line in CommandLine.arguments.dropFirst() {
    let part = line.components(separatedBy: ",")
    var log = ""
    Review(held: { has(part[0], $0) }, allowed: { $1(has(part[1], $0)) }, ask: {
        log += $0 == .screen ? "s" : "c"
        $1(has(part[2], $0))
    }).run([.screen, .control]) { new, asked in log += (new ? " restart" : "") + (asked ? " asked" : "") }
    print(log)
}
""")
            binary = root / "test"
            subprocess.run(["xcrun", "swiftc", Path(__file__).with_name("Permissions.swift"), main, "-o", binary],
                           check=True)
            shown = subprocess.check_output([binary, *map(",".join, cases)], text=True).splitlines()
            self.assertEqual(shown, ["", " restart", " restart", "c restart asked", "sc restart asked",
                                     "c restart asked", "c asked", "s asked", "s restart asked"])

    @unittest.skipUnless(sys.platform == "darwin", "requires Swift on macOS")
    def test_a_keyboard_layout_is_noticed_behind_other_apps(self):
        with tempfile.TemporaryDirectory() as work:
            main = Path(work) / "main.swift"
            main.write_text("""
import AppKit
import Carbon
let center = DistributedNotificationCenter.default()
center.suspended = true // As macOS does for an app that is not in front.
let facts = Facts()
facts.send = { if $0.hasPrefix("keys ") { print("told"); exit(0) } }
center.post(name: NSNotification.Name(kTISNotifySelectedKeyboardInputSourceChanged as String), object: nil)
RunLoop.main.run(until: Date().addingTimeInterval(5))
print("nothing")
""")
            binary = Path(work) / "test"
            subprocess.run(["xcrun", "swiftc", Path(__file__).with_name("Facts.swift"), main, "-o", binary], check=True)
            self.assertEqual(subprocess.check_output([binary], text=True), "told\n")

    def test_library_paths_and_os_floor(self):
        with patch.object(package, "run"), patch.object(package.desktop, "minimum_version") as minimum, \
                patch.object(package.desktop, "dependencies") as libraries:
            minimum.return_value = (13, 0)
            libraries.return_value = ["/usr/lib/libSystem.B.dylib"]
            package.check_binary(Path("Rubylight"))
            minimum.return_value = (14, 0)
            with self.assertRaisesRegex(ValueError, "newer macOS"):
                package.check_binary(Path("Rubylight"))
            minimum.return_value = (11, 0)
            libraries.return_value = ["/opt/homebrew/lib/libopus.dylib"]
            with self.assertRaisesRegex(ValueError, "outside"):
                package.check_binary(Path("Rubylight"))

    @unittest.skipUnless(sys.platform == "darwin", "Needs lipo and otool")
    def test_a_real_program_passes_the_check(self):
        with tempfile.TemporaryDirectory() as work:
            main, binary = Path(work) / "main.swift", Path(work) / "test"
            main.write_text("print(1)\n")
            for arch in ("arm64", "x86_64"):
                subprocess.run(["xcrun", "swiftc", "-target", f"{arch}-apple-macosx{package.MINIMUM}", main, "-o", binary], check=True)
                if arch == "arm64":
                    package.check_binary(binary)
                else:
                    self.assertRaises(subprocess.CalledProcessError, package.check_binary, binary)

    def test_signing_requires_runtime_and_timestamp_without_exceptions(self):
        target = Path("Rubylight.app")
        self.assertEqual(package.sign_command("-", target), ["codesign", "--force", "--sign", "-", str(target)])
        self.assertEqual(package.sign_command("Developer ID Application", target),
                         ["codesign", "--force", "--sign", "Developer ID Application",
                          "--options", "runtime", "--timestamp", str(target)])

    def test_project_identity_is_bound_to_the_certificate(self):
        fingerprint = "AB" * 20
        args = package.sign_command(fingerprint, Path("Rubylight.app"),
                                    self_signed=True, identifier=package.ID)
        requirement = args[args.index("-r") + 1]
        self.assertIn(f'identifier "{package.ID}"', requirement)
        self.assertIn(f'and certificate leaf = H"{fingerprint}"', requirement)
        for value in ("-", "", "Rubylight Host Signing"):
            with self.assertRaises(ValueError):
                package.sign_command(value, Path("Rubylight.app"), self_signed=True)

    def test_each_unsigned_build_has_a_separate_identifier(self):
        self.assertNotEqual(package.bundle_id("-"), package.ID)
        self.assertEqual(package.bundle_id("AB" * 20), package.ID)

    def test_notarization_staples_the_app_and_final_image(self):
        with tempfile.TemporaryDirectory() as work, patch.object(package, "run") as run:
            root = Path(work)
            app, archive, image = root / "Rubylight.app", root / "app.zip", root / "host.dmg"
            package.notarize(app, "profile", archive=archive)
            package.notarize(image, "profile")
            self.assertEqual([call.args for call in run.call_args_list], [
                ("xcrun", "notarytool", "submit", archive, "--keychain-profile", "profile", "--wait"),
                ("xcrun", "stapler", "staple", app),
                ("xcrun", "stapler", "validate", app),
                ("xcrun", "notarytool", "submit", image, "--keychain-profile", "profile", "--wait"),
                ("xcrun", "stapler", "staple", image),
                ("xcrun", "stapler", "validate", image),
            ])
