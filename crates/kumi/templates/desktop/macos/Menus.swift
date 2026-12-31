// Written once by `kumi desktop macos`; yours from here on.
import Cocoa

/// Builds the native macOS menu bar, including shortcuts from `[desktop]` in `kumi.toml`.
final class AppMenus: NSObject {
    @MainActor
    func build() -> NSMenu {
        let main = NSMenu()

        // App menu
        let appItem = NSMenuItem()
        let appMenu = NSMenu()
        appMenu.addItem(withTitle: "About \(AppConfig.name)", action: #selector(NSApplication.orderFrontStandardAboutPanel(_:)), keyEquivalent: "")
        if AppConfig.updateURL != nil {
            let upd = appMenu.addItem(withTitle: "Check for Updates…", action: #selector(checkForUpdates), keyEquivalent: "")
            upd.target = self
        }
        appMenu.addItem(NSMenuItem.separator())
        appMenu.addItem(withTitle: "Hide \(AppConfig.name)", action: #selector(NSApplication.hide(_:)), keyEquivalent: "h")
        let hideOthers = appMenu.addItem(withTitle: "Hide Others", action: #selector(NSApplication.hideOtherApplications(_:)), keyEquivalent: "h")
        hideOthers.keyEquivalentModifierMask = [.command, .option]
        appMenu.addItem(withTitle: "Show All", action: #selector(NSApplication.unhideAllApplications(_:)), keyEquivalent: "")
        appMenu.addItem(NSMenuItem.separator())
        appMenu.addItem(withTitle: "Quit \(AppConfig.name)", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
        appItem.submenu = appMenu
        main.addItem(appItem)

        // File menu (+ configured shortcuts)
        let fileItem = NSMenuItem()
        let fileMenu = NSMenu(title: "File")
        for (idx, sc) in AppConfig.shortcuts.enumerated() {
            let item = NSMenuItem(title: sc.label, action: #selector(runShortcut(_:)), keyEquivalent: sc.key)
            item.tag = idx
            item.target = self
            item.keyEquivalentModifierMask = modifierMask(sc.modifiers)
            fileMenu.addItem(item)
        }
        if !AppConfig.shortcuts.isEmpty {
            fileMenu.addItem(NSMenuItem.separator())
        }
        fileMenu.addItem(withTitle: "Close Window", action: #selector(NSWindow.performClose(_:)), keyEquivalent: "w")
        fileItem.submenu = fileMenu
        main.addItem(fileItem)

        // Edit menu (standard copy/paste/select-all for WKWebView inputs)
        let editItem = NSMenuItem()
        let editMenu = NSMenu(title: "Edit")
        editMenu.addItem(withTitle: "Undo", action: Selector(("undo:")), keyEquivalent: "z")
        editMenu.addItem(withTitle: "Redo", action: Selector(("redo:")), keyEquivalent: "Z")
        editMenu.addItem(NSMenuItem.separator())
        editMenu.addItem(withTitle: "Cut", action: #selector(NSText.cut(_:)), keyEquivalent: "x")
        editMenu.addItem(withTitle: "Copy", action: #selector(NSText.copy(_:)), keyEquivalent: "c")
        editMenu.addItem(withTitle: "Paste", action: #selector(NSText.paste(_:)), keyEquivalent: "v")
        editMenu.addItem(withTitle: "Select All", action: #selector(NSText.selectAll(_:)), keyEquivalent: "a")
        editItem.submenu = editMenu
        main.addItem(editItem)

        // View menu
        let viewItem = NSMenuItem()
        let viewMenu = NSMenu(title: "View")
        let back = viewMenu.addItem(withTitle: "Back", action: #selector(goBack), keyEquivalent: "[")
        back.target = self
        let forward = viewMenu.addItem(withTitle: "Forward", action: #selector(goForward), keyEquivalent: "]")
        forward.target = self
        let reload = viewMenu.addItem(withTitle: "Reload", action: #selector(reloadPage), keyEquivalent: "r")
        reload.target = self
        viewMenu.addItem(NSMenuItem.separator())
        let full = viewMenu.addItem(withTitle: "Toggle Full Screen", action: #selector(NSWindow.toggleFullScreen(_:)), keyEquivalent: "f")
        full.keyEquivalentModifierMask = [.command, .control]
        viewItem.submenu = viewMenu
        main.addItem(viewItem)

        // Window menu
        let windowItem = NSMenuItem()
        let windowMenu = NSMenu(title: "Window")
        windowMenu.addItem(withTitle: "Minimize", action: #selector(NSWindow.performMiniaturize(_:)), keyEquivalent: "m")
        windowMenu.addItem(withTitle: "Zoom", action: #selector(NSWindow.performZoom(_:)), keyEquivalent: "")
        windowItem.submenu = windowMenu
        main.addItem(windowItem)

        return main
    }

    private func modifierMask(_ list: [String]) -> NSEvent.ModifierFlags {
        var mask: NSEvent.ModifierFlags = []
        for m in list {
            switch m {
            case "cmd", "meta", "super": mask.insert(.command)
            case "ctrl", "control": mask.insert(.control)
            case "alt", "opt", "option": mask.insert(.option)
            case "shift": mask.insert(.shift)
            default: break
            }
        }
        return mask
    }

    @MainActor @objc private func runShortcut(_ sender: NSMenuItem) {
        guard sender.tag >= 0 && sender.tag < AppConfig.shortcuts.count else { return }
        let sc = AppConfig.shortcuts[sender.tag]
        if let path = sc.path {
            DesktopShell.shared.navigate(path: path)
        } else if let event = sc.event {
            DesktopShell.shared.dispatchEvent(event)
        }
    }

    @MainActor @objc private func reloadPage() { DesktopShell.shared.reload() }
    @MainActor @objc private func goBack() { DesktopShell.shared.goBack() }
    @MainActor @objc private func goForward() { DesktopShell.shared.goForward() }
    @MainActor @objc private func checkForUpdates() { DesktopShell.shared.checkForUpdates(interactive: true) }
}
