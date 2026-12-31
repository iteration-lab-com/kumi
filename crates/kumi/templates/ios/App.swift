// Written once by `kumi mobile ios`; yours from here on.
import SwiftUI

@main
struct {{TYPE}}App: App {
    @UIApplicationDelegateAdaptor(KumiAppDelegate.self) var appDelegate

    var body: some Scene {
        WindowGroup {
            // The tabs and stacks from kumi.toml, around the app's pages (Generated/Shell.swift).
            ShellView()
        }
    }
}
