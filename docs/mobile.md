# Native apps

```
kumi mobile ios        # mobile/ios: an Xcode project
kumi mobile android    # mobile/android: a Gradle project
kumi mobile ios --out ../invoicing-ios
```

Each command writes a native app project around the pages the server already renders. The app has a native tab bar and a native navigation stack; what is inside each screen is the page, in a web view, until you replace that page with a native screen. The typed client ([clients.md](clients.md)) is part of the project and signed in as the pages are.

- **iOS**: Swift, SwiftUI and `WKWebView`. No packages. Xcode 16 or newer, iOS 16 or newer.
- **Android**: Kotlin, fragments and `WebView`, built in code (no layout files). Three AndroidX libraries (`core-ktx`, `fragment-ktx`, `swiperefreshlayout`) and nothing else. Android 7 (API 24) or newer. The project names the Android Gradle plugin 9.5.3 (which brings its own Kotlin), Gradle 9.9.3, and API 36 to compile against. It was built on JDK 17.

**What has been proven.** The iOS project is built for the simulator with `xcodebuild` by the test suite, as generated and with a native screen in place of one page (`crates/kumi/tests/mobile.rs`), and was run in a simulator against `kumi serve` of the example: sign in, tabs, a pushed page, a form, pull to refresh, sign out, a native screen updating live. The Android project is built to a debug APK with Gradle by the test suite, as generated and with a native screen in place of one page, with no compiler warning (Gradle 9.9.3, Android Gradle plugin 9.5.3, API 36, JDK 17); the project of an app whose page takes every kind of input (text and a number in the path; numbers, texts, flags, a date, a time and lists in the query string) is compiled the same way, since the example's pages take only a number in the path. It was run in an emulator (Android 16, API 36) against `kumi serve` of the example: the sign-in cover, two tabs, a pushed page with the back arrow, a form that comes back to its page, the list below reloaded, a live page updating itself, pull to refresh, sign out, sign in as someone else, the session kept between launches, and a native customers list that follows a change made on the server and pushes a page. On the wider contract (2026-12-05, the same emulator) the app was built and run again: the password sign-in, the invoice list, the native customers list on the typed client with the web view's session. With one more page that holds the links, the shell was watched to refuse a `data:` page, cancel a move to a `blob:` address (which showed under the app's bars once the rule's line was taken out), let `about:blank` through, and hand a link to another port of its own host to the system's browser ([security.md](security.md), "Generated clients and app projects"). An app with `mode = "choose"` was run there as well (2026-12-30): an `http` address and a server of another app refused, the right one opened and kept over a restart, and a `join` link that only filled the address in. The example's attachment form was used there too: the file input opened the system's picker, the chosen PDF was posted, and the invoice's page listed it.

Where the tools are missing the tests say so and check what is generated for form only. For Android they look for an SDK in `ANDROID_HOME` (or the usual folder under the home directory) and for `gradle` on the `PATH`; `KUMI_GRADLE=<path of a gradle>` names one that is not there.

**Not proven on Android**: the project opened in Android Studio, a phone, a version of Android older than 16 (the project allows 7 and newer), a server on `https`, a release build, and a link another app takes (`mailto:`, `tel:`).

## What the app is told: `[mobile]` in kumi.toml

```toml
[mobile]
name = "Invoicing"                 # under the icon. Default: the app's name.
id = "com.example.invoicing"       # bundle id and Android application id. Default: com.example.<name>
url = "https://invoicing.example"  # where the server is. Default: http://127.0.0.1:8080
mode = "remote"                    # "remote" (default), or "choose": the user picks the server
scheme = "invoicing"               # optional custom URL scheme (invoicing://...)
domains = ["invoicing.example"]    # optional Universal Links / Android App Links hostnames
accent = "#2F6FED"                 # optional 6-digit hex tint / accent color
appearance = "system"              # "system" (default), "light" or "dark"
push = false                       # enable push notification registration hooks
biometrics = false                 # enable Face ID / Touch ID bridge (adds NSFaceIDUsageDescription)
offline = true                     # live connectivity monitor, offline HTML cache + banner (default true)
icon = "static/icon.png"           # optional square PNG -> iOS AppIcon + Android mipmap-* icons
splash_bg = "#111318"              # optional 6-digit hex launch background (no white flash in dark mode)
tabs = [
  { page = "invoices/list", title = "Invoices", icon = "doc.text", android_icon = "doc" },
  { page = "customers/list", title = "Customers", icon = "person.2", android_icon = "users" },
]
```

All of it is optional.

- **`tabs`**: two to five pages, each a script id. A tab's page must open with no input: no parameter in its route, and every input field optional. The short form `tabs = ["invoices/list", "customers/list"]` takes each title from the page's `title`. `icon` is an SF Symbol name for iOS; optional `android_icon` (or `icon` fallback) picks the Android tab bar icon glyph.
- **Without `tabs`** the app is one navigation stack that starts at the page at `GET /`.
- **`url`** is compiled into the app. For a simulator on the machine that runs `kumi serve`, the default is right. In the Android project a loopback address is written as `10.0.2.2`, which is how an emulator reaches the machine it runs on. For a phone, name a server the phone can reach.
- **`mode = "choose"`**: the app asks for its server on first launch, checks that it runs this app, and keeps the address. `url` is then optional and only fills the address in. Only `https` is taken, except for the device itself (`http://localhost`, `http://127.0.0.1`, `http://[::1]`); on Android the app's network configuration holds it to that as well. `window.kumiNative.changeServer()` brings the page back, and `<scheme>://join?server=https://team.example.com` fills an address in and waits for the user. All of it is the same as on the desktop: [desktop.md](desktop.md#the-user-picks-the-server-mode--choose). In an Android emulator a server on your own machine is reached with `adb reverse tcp:8080 tcp:8080` and `http://localhost:8080`.
- **`scheme` & `domains`**: custom URL scheme (`myapp://invoices/3`) and Universal Links / Android App Links (`https://app.example/invoices/3`) route straight into the native tab and navigation stack.
- **`accent` & `appearance`**: tint color and light/dark/system theme applied natively on both iOS and Android (including dark status/nav bars and `kumi-dark` class sync on Android).
- **`offline` (default `true`)**: native connectivity monitor (`NWPathMonitor` on iOS, `ConnectivityManager.NetworkCallback` on Android) plus an on-disk stale-while-revalidate HTML cache (purged on sign-out / session change). Visited pages still render when offline with an *"Offline — showing cached page"* banner and Retry button, and refresh live automatically when connectivity returns.
- **`icon` & `splash_bg`**: supply one square PNG (e.g. `1024x1024`) to automatically generate `AppIcon.appiconset` (iOS) and `res/mipmap-{mdpi..xxxhdpi}/ic_launcher.png` (Android). Set `splash_bg` to match dark backgrounds so there is no white flash on cold start.
- **Native JS bridge (`window.kumiNative`)**: every web view exposes `haptic`, `copy`, `share`, `openExternal`, `notify` (local notifications on both iOS and Android), `biometricAuth` (iOS Face ID / Touch ID), `push.register` (iOS `KumiAppDelegate` token capture), `storage` (Keychain on iOS, `SharedPreferences` on Android), `changeServer()` (with `mode = "choose"`) and `network.online()`. Only the page itself reaches it, never a frame inside the page. Native JS `alert`/`confirm`/`prompt` dialogs work on both iOS (`UIAlertController`) and Android (`AlertDialog`). Views can also trigger haptics, copy, share and external links declaratively via `data-native-haptic`, `data-native-copy`, `data-native-share-url` and `data-native-open`.

`kumi mobile` says what is wrong with the table and what to write instead. `kumi check` does not look at it.

## What is written, and what is yours

```
mobile/ios/
  Invoicing.xcodeproj/        written once
  Info.plist                  written once
  App/
    App.swift                 written once: the app's entry point
    Screens.swift             written once: your native screens
    Generated/
      Routes.swift            every run: the server's address, the tabs, every page as a case with its input
      Bridge.swift            every run: window.kumiNative JS bridge (haptics, share, Keychain, Face ID)
      Shell.swift             every run: tabs, stacks, web view, session, offline banner, downloads, alerts
      Client.swift            every run: the typed client

mobile/android/
  settings.gradle.kts, build.gradle.kts, gradle.properties, app/build.gradle.kts    written once
  gradle/wrapper/gradle-wrapper.properties                                          written once: which Gradle builds it
  app/src/main/AndroidManifest.xml                                                  written once
  app/src/main/java/<id>/
    MainActivity.kt           written once
    Screens.kt                written once: your native screens
    generated/
      Routes.kt, Bridge.kt, Shell.kt, ServerPicker.kt     every run
  app/src/main/java/kumi/client/Client.kt                                         every run
```

Run the command again whenever a spec or `[mobile]` changes. Files under `Generated/` are written again; everything else is left alone once it exists, so the project settings, the manifest and your screens are safe. (A changed `name` or `id` therefore does not reach a project that exists: change it in the project too.) The Xcode project keeps its `App` folder in step with the disk, so a new Swift file needs no change to the project.

Building:

```
xcodebuild -project mobile/ios/Invoicing.xcodeproj -scheme Invoicing -sdk iphonesimulator -configuration Debug build
```

For Android, open `mobile/android` in Android Studio, or build from the command line:

```
cd mobile/android
gradle wrapper              # once, with a Gradle 9.6 or newer: adds ./gradlew
./gradlew assembleDebug     # app/build/outputs/apk/debug/app-debug.apk
```

The SDK is found through `ANDROID_HOME`, or a `local.properties` with `sdk.dir=<path>`. It needs the platform `android-36`; the plugin fetches the build tools it wants (36.0.0) into the SDK when they are missing and the SDK's licence is accepted. The versions are in `build.gradle.kts`, `app/build.gradle.kts` and `gradle/wrapper/gradle-wrapper.properties`, and are yours to move: the Android Gradle plugin 9.5.3 does not run on a Gradle older than 9.6. This path was run with Gradle 9.9.3, which left the version in `gradle-wrapper.properties` as it was; an older Gradle may write its own version there.

## How the app behaves

- **A link to another page of the app** is a native push onto the stack, with the system's transition and back gesture. A link to a tab's own page switches to that tab. A link back to a page already on the stack goes back to it.
- **A link to anywhere else** (another site, `mailto:`, `tel:`) opens in the system browser or the app that handles it.
- **A form** is posted by the page, as in a browser. When the server sends the browser back to the same page, it loads again in place. When it sends it elsewhere (`redirect = "/invoices/{id}"`), that page is pushed. Either way every other screen loads again in the background, so going back never shows what was true before the form.
- **Signing in.** When the server sends a signed-out caller to `login` from `kumi.toml`, the sign-in page comes up over the whole app. When it moves on, the cover goes away, every tab starts over at its own page, and everything loads again. Signing out through a page brings the cover back.
- **One session.** The web view's cookie store keeps the session between launches. The shell hands the same value to the typed client, and a sign-in or sign-out made through the client is written back to the store.
- **Pull to refresh** on every page; on iOS it also asks for the page's stylesheets and scripts again.
- **Live pages** keep updating themselves, as in a browser.
- **The bar's title** is the page's `<title>` without the app's own name at either end: `Invoices · Invoicing` shows as `Invoices`.
- **The page can tell it is inside the app.** `<html>` gets the classes `kumi-app` and `kumi-ios` or `kumi-android`, and the user agent ends in `Kumi-Mobile/ios` or `Kumi-Mobile/android`. Hide in the stylesheet what the native bars already show:

  ```css
  .kumi-app header a { display: none; }
  ```

  On Android the class is set when the page becomes visible, not before, so what it hides can show for a moment.

Static files are cached by the web view for the hour the server allows; while changing a stylesheet, pull to refresh.

## Replacing a page with a native screen

Every page goes through one function. Return a screen for a page and the shell shows it wherever the app would have shown that page: as a tab, pushed from a link, opened from another native screen.

iOS, `App/Screens.swift` (this example is built by the tests):

```swift
@MainActor
func nativeScreen(for page: Page, shell: Shell) -> AnyView? {
    switch page {
    case .customersList:
        return AnyView(CustomersScreen(shell: shell))
    default:
        return nil
    }
}

struct CustomersScreen: View {
    @ObservedObject var shell: Shell
    @State private var customers: [CustomersListCustomersRow] = []
    @State private var problem: String?

    var body: some View {
        List(customers, id: \.id) { customer in
            Button {
                shell.open(.customersShow(CustomersShowInput(id: customer.id)))
            } label: {
                VStack(alignment: .leading, spacing: 2) {
                    Text(customer.name)
                    Text(customer.email).font(.footnote).foregroundStyle(.secondary)
                }
            }
            .tint(.primary)
        }
        .overlay {
            if let problem {
                Text(problem).foregroundStyle(.secondary)
            }
        }
        .navigationTitle("Customers")
        // Starts again whenever the shell reloads its pages, which it does after a sign-in.
        .task(id: shell.generation) {
            for await result in shell.client.watchCustomersList() {
                switch result {
                case .success(let page):
                    customers = page.customers
                    problem = nil
                case .failure(.unauthorized):
                    shell.signIn()
                case .failure(let error):
                    problem = error.failure.message
                }
            }
        }
    }
}
```

- `Page` (in `Routes.swift`) has one case per page, with the page's typed input: `.customersList`, `.invoicesShow(InvoicesShowInput)`. An address the build does not know is `.other(path)` and is always shown as a web page.
- `shell.client` is the typed client. `shell.open(page)` pushes a page, native or not. `shell.back()` drops the top screen. `shell.signIn()` brings up the sign-in page. `shell.reload()` loads every web page on screen again: call it after a native screen changed data through the client.
- `shell.generation` counts up when the pages reload; a `.task(id:)` on it starts a screen's loading again.

Android, `Screens.kt`, is the same idea with a fragment (this example is built by the tests too; its imports are in `crates/kumi/tests/mobile/Screens.kt`):

```kotlin
fun nativeScreen(page: Page, shell: Shell): Fragment? = when (page) {
    is Page.CustomersList -> CustomersFragment()
    else -> null
}

class CustomersFragment : Fragment(), Reloadable, Titled {
    override val title = "Customers"
    private var list: ListView? = null
    private var watching: AutoCloseable? = null

    override fun onCreateView(inflater: LayoutInflater, container: ViewGroup?, savedInstanceState: Bundle?): View {
        val view = ListView(requireContext())
        list = view
        reload()
        return view
    }

    override fun reload() {
        val shell = (activity as? ShellHost)?.shell ?: return
        watching?.close()
        // The client calls back on a thread of its own; views are touched on the main thread.
        watching = shell.client.watchCustomersList { result ->
            list?.post {
                when (result) {
                    is KumiResult.Ok -> {
                        val rows = result.value.customers
                        list?.adapter = ArrayAdapter(requireContext(), android.R.layout.simple_list_item_1, rows.map { it.name })
                        list?.setOnItemClickListener { _, _, at, _ -> shell.open(Page.CustomersShow(CustomersShowInput(id = rows[at].id))) }
                    }
                    is KumiResult.Failed -> if (result.error == CustomersListError.UNAUTHORIZED) shell.signIn()
                }
            }
        }
    }

    override fun onDestroyView() {
        watching?.close()
        list = null
        super.onDestroyView()
    }
}
```

A fragment that is `Reloadable` is told to load again after a sign-in and after a form went through; one that is `Titled` gives the bar its title. `close()` on a subscription may be called on the main thread, as here.

## What it suits, and what Apple asks

This suits apps whose screens are content and forms: internal tools, business apps, the mobile side of a web product. It does not suit games, or anything that draws its own interface or needs to work without a connection.

**Apple rejects apps that are a web site in a wrapper** (App Store Review Guideline 4.2, minimum functionality). What the shell gives you towards more than that is native navigation and the hook for native screens; what makes the difference in review is what you build with the hook. Make the screens people use most native, with the typed client and its live subscriptions, and use what a browser cannot: the camera, notifications, widgets, the share sheet. An app that is the generated shell and nothing else should be expected to be rejected. Google Play has no rule this strict, but an app of web pages alone is thin there too.

## Limits

- **Online-first.** Pages render on the server; offline mode displays a native banner and auto-reloads on reconnect rather than running a local SQLite replica on the phone (for local-first desktop apps, see [desktop.md](desktop.md)).
- **Push delivery & store signing are yours to wire.** Setting `push = true` adds the iOS registration hook and `shell.pushToken`; connecting APNs/FCM server credentials, app icons, and store certificates happens in Xcode / Android Studio.
- **File downloads.** iOS downloads non-HTML responses (`FileAnswer` PDFs/CSVs) via `WKDownloadDelegate` and presents the native share sheet; Android hands downloads to the system `DownloadManager` (carrying the session cookie).
- **A page that needs input cannot be a tab.**
- **A project written before `mode = "choose"` was set** keeps its `Info.plist` and `AndroidManifest.xml`: on Android, add `android:networkSecurityConfig="@xml/kumi_network_security"` to `<application>` and take `usesCleartextTraffic` out, or let `kumi mobile android` write the project anew.
- **`http://` only for development.** iOS allows it for the local network alone (`NSAllowsLocalNetworking`). The Android manifest allows it when `url` was `http://` at the time the project was first written.
- **`kumi check` does not check `[mobile]`**; `kumi mobile` does.
