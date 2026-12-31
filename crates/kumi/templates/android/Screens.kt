// Written once by `kumi mobile android`; yours from here on.
//
// Every page is shown as the server renders it, unless this function returns a fragment for
// it. A native screen gets its data from the typed client (`shell.client`, signed in as the
// web pages are; call it from a background thread) and moves on with `shell.open(...)`.
// docs/mobile.md has a whole example.
package {{PACKAGE}}

import androidx.fragment.app.Fragment

fun nativeScreen(page: Page, shell: Shell): Fragment? = when (page) {
    // is Page.CustomersList -> CustomersFragment()
    else -> null
}
