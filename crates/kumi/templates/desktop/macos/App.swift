// Written once by `kumi desktop macos`; yours from here on.
import Cocoa

@main
@MainActor
final class AppDelegate: NSObject, NSApplicationDelegate {
    private let menus = AppMenus()

    static func main() {
        let app = NSApplication.shared
        app.setActivationPolicy(.regular)
        let delegate = AppDelegate()
        app.delegate = delegate
        app.run()
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        NSApp.mainMenu = menus.build()
        DesktopShell.shared.launch()
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        !(AppConfig.tray || AppConfig.hideOnClose)
    }

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        if !flag {
            DesktopShell.shared.showWindow()
        }
        return true
    }

    func applicationWillTerminate(_ notification: Notification) {
        DesktopShell.shared.shutdown()
    }
}
