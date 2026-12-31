// Written once by `kumi mobile ios`; yours from here on.
//
// Every page is shown as the server renders it, unless this function returns a screen for it.
// A native screen gets its data from the typed client (`shell.client`, signed in as the web
// pages are) and moves on with `shell.open(...)`. docs/mobile.md has a whole example.
import SwiftUI

@MainActor
func nativeScreen(for page: Page, shell: Shell) -> AnyView? {
    switch page {
    // case .customersList:
    //     return AnyView(CustomersScreen(shell: shell))
    default:
        return nil
    }
}
