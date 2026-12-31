# Desktop apps

```
kumi desktop macos              # desktop/macos: native AppKit + WKWebView project
kumi desktop linux              # desktop/linux: native WebKitGTK (tao + wry) project
kumi desktop windows            # desktop/windows: native WebView2 (tao + wry) project
kumi desktop build --release    # build the Kumi server + native desktop bundle for this OS
kumi desktop dev                # build and launch the local desktop app right away
```

One Kumi app serves the web, mobile (`kumi mobile`), and desktop (`kumi desktop`) from the same scripts, schema, and views.

By default (`mode = "local"`), `kumi desktop build` compiles the Kumi app binary and bundles it inside the native desktop shell. When the user opens the desktop app:

1. The native shell launches the embedded Kumi binary on `127.0.0.1:0` (ephemeral loopback port) with its SQLite database, `.secrets`, and files stored in a user-private OS application-data directory (`0700` folder and `0600` `.secrets` / `app.db*` on macOS and Linux: `~/Library/Application Support/<id>/`, `$XDG_DATA_HOME/<id>/`, or `%APPDATA%\<id>\` on Windows).
2. A per-launch random `KUMI_DESKTOP_TOKEN` protects every HTTP endpoint on the local port from other local processes and browser tabs; the shell bootstraps its webview via `/_kumi/desktop-auth?token=...` (setting an `HttpOnly; SameSite=Strict` cookie).
3. `KUMI_DESKTOP_STDIN_WATCH=1` ties the embedded server's lifetime to the shell's stdin pipe so the server shuts down cleanly the instant the desktop app exits or crashes — never leaving orphan processes.
4. The native OS webview renders the app immediately (typically ~10–50 ms cold start, ~10–15 MB server RSS, no bundled Chromium).

Set `mode = "choose"` when every customer or team runs a server of their own: the app asks for its address on first launch ([below](#the-user-picks-the-server-mode--choose)).

Set `mode = "remote"` and `url = "https://app.example.com"` to ship a lightweight native desktop wrapper around a hosted Kumi server or external SPA instead (in `mode = "remote"`, no local HTML `page` script is required — `start` defaults to `"/"` and accepts any relative path like `"/?mode=desktop"`).

## `[desktop]` in `kumi.toml`

```toml
[desktop]
name = "Invoicing"                  # window title & app name. Default: app name
id = "com.your-company.invoicing"   # reverse-DNS bundle id (letters, digits, hyphens). Default: com.example.<name>
version = "1.0.0"                   # optional semver for Info.plist / Cargo.toml / updater. Default: "1.0.0"
mode = "local"                      # "local" (embedded server, default), "remote" or "choose" (the user picks)
url = "http://127.0.0.1:8080"       # required when mode = "remote"; with "choose" optional: fills the address in
start = "invoices/list"             # first page script id or relative "/..." route path. Default: GET / or "/"
width = 1200                        # initial window width (320..=7680)
height = 800                        # initial window height (240..=4320)
min_width = 640
min_height = 480
titlebar = "inset"                  # "default", "inset" or "hidden"
tray = false                        # optional menu bar / system tray icon
hide_on_close = false               # macOS: Cmd+W / red close hides to Dock without suspending WebSockets; Cmd+Q quits
domains = ["accounts.example.com", "*.auth.example.com"]  # extra HTTPS hosts kept inside the webview (e.g. OAuth/SSO); shown, without the native bridge
scheme = "invoicing"                # optional custom URL scheme (invoicing://...)
accent = "#2F6FED"                  # optional 6-digit hex accent color
appearance = "system"               # "system", "light" or "dark"
icon = "static/icon.png"            # optional square PNG (e.g. 1024x1024) -> .icns / PNGs / .ico
update_url = "https://releases.example.com/latest.json"  # optional HTTPS update manifest URL
shortcuts = [
  { key = "cmd+k", event = "kumi:palette", label = "Command Palette" },
  { key = "cmd+1", page = "invoices/list", label = "Invoices" },
  { key = "cmd+2", path = "/settings", label = "Settings" },  # relative path (useful in mode = "remote")
]

[desktop.permissions]               # optional: emit Info.plist usage descriptions & auto-grant same-origin WKWebView media
microphone = true                   # true (default prompt) or custom usage description string
camera = true
screen_capture = true
```

All fields are optional (except `url` when `mode = "remote"`). `kumi desktop` validates `[desktop]` with actionable `fix:` hints; `kumi check` ignores it.

## The user picks the server: `mode = "choose"`

```toml
[desktop]
mode = "choose"
id = "com.your-company.teamroom"    # what the server must say it is
name = "Team Room"
scheme = "teamroom"                 # optional: teamroom://join?server=...
url = "https://app.example.com"     # optional: fills the address in, the user still says yes
```

One app for many servers. `[mobile]` takes the same key and behaves the same ([mobile.md](mobile.md)).

1. **First launch** shows one page with one field. `team.example.com` means `https://team.example.com`; whatever follows the host is dropped.
2. **Only `https`.** `http` is taken for this machine alone: `127.0.0.1`, `localhost` and `[::1]`. An address with a user name in it is refused.
3. **The app asks before it connects.** It reads `GET /_kumi/app-info` from the address and goes on only when the answer names this app's `id`. Otherwise the page says what is wrong and keeps what was typed: the server cannot be reached, it is no server of this app, it runs another app (with its name), or it sends visitors on to another address.
4. **The address is kept** in the app's data folder (`server.url`, mode `0600` on Linux; `UserDefaults` on macOS and iOS; `SharedPreferences` on Android). The next launch opens the app at once. When the server does not answer, a desktop app shows the page again with the address in it; a phone shows its offline page, or a kept copy of the last one.
5. **Changing it**: **Change Server…** in the macOS app menu, `Ctrl+Shift+S` on Linux and Windows (on Linux also an action of the launcher's icon, or `--change-server`), and on every platform `window.kumiNative.changeServer()`, for a link in your own settings page:

   ```html
   <button type="button" id="change-server">Change server</button>
   <script src="/static/settings.js" defer></script>
   ```

   ```js
   // static/settings.js; in a browser there is nothing to change, so nothing happens
   document.getElementById("change-server").onclick = () => window.kumiNative?.changeServer?.();
   ```

   Until another server is picked, the old one stays; Cancel goes back to it. What `window.kumiNative.storage` holds is kept per server: one server never reads what another one stored.
6. **An invitation** is a link: `teamroom://join?server=https%3A%2F%2Fteam.example.com`. It fills the address in, says that a link asked for it, and waits for the user. A link never connects by itself, and one that names an address the app would not take says so.

**The server's side** is there without a setting: an app with `[desktop]` or `[mobile]` in its `kumi.toml` answers

```
GET /_kumi/app-info
{"app_id":"com.your-company.teamroom","name":"Team Room","kumi":"0.1.36"}
```

to anyone, signed in or not. Where `[desktop]` and `[mobile]` have different ids, `ids` lists both. An app with neither table has no such address, and nothing of it in its binary. The answer says which app a server runs; it does not prove who runs it: that is what `https` and the host's name are for ([security.md](security.md#generated-clients-and-app-projects)).

**Limits.** On Linux and Windows a second start only brings the running app to the front, so an invitation link or `--change-server` counts when the app is not running. On Windows and Linux the address is asked with the system's `curl`; without it the page asks by itself.

## Generated vs author-owned files

Re-run `kumi desktop <platform>` whenever specs or `[desktop]` change: generated files are refreshed while your custom files are preserved untouched.

- **macOS (`desktop/macos/`)** — zero external packages; builds in ~2 seconds with `swiftc` into `build/<Target>.app`:
  - Overwritten every run: `Generated/Config.swift`, `Generated/Routes.swift`, `Generated/Client.swift`, `Generated/Bridge.swift`, `Generated/Shell.swift` (single-instance focus handoff, window geometry persistence, local server launcher, App Nap exemption when `hide_on_close`/media/tray is enabled, same-origin WebRTC media capture grants, manifest auto-updater, native alerts & downloads)
  - Written once (yours): `App.swift`, `Menus.swift`, `Info.plist`, `build.sh` (`./build.sh --arch arm64|x86_64|universal [--sign "<identity>"]`)
  - When `icon` is set: `Resources/AppIcon.icns` (128/256/512/1024 embedded PNGs)
- **Linux (`desktop/linux/`)** and **Windows (`desktop/windows/`)** — Rust + `tao` + `wry` using the system WebKitGTK / WebView2:
  - Overwritten every run: `src/generated/mod.rs`, `src/generated/config.rs`, `src/generated/server_origin.rs`, `src/generated/server_pick.rs`, `src/generated/picker.html` (`mode = "choose"`), `src/generated/shell.rs` (single-instance lock, window geometry persistence, keyboard shortcuts, `pickFile`/`saveFile` dialogs, CLI deep links, local server launcher, manifest updater)
  - Written once (yours): `Cargo.toml`, `src/main.rs`, `build.sh` (Linux AppDir + `.desktop` with scheme handler) or `build.ps1` (Windows bundle)
  - When `icon` is set: `icons/256x256.png` & `icons/512x512.png` (Linux) or `app.ico` (Windows)

## Native JS bridge (`window.kumiNative`) & declarative attributes

Every Kumi Desktop, Mobile, and Web page exposes the same `window.kumiNative` surface (gracefully falling back on the web):

- `window.kumiNative.platform` (`"macos"`, `"linux"`, `"windows"`, `"ios"`, `"android"`, `"web"`), `.isDesktop`, `.isMobile`
- `copy(text)`, `share({ title, text, url })`, `openExternal(url)`, `notify({ title, body })`
- `setTitle(title)`, `setBadge(label)`, `haptic(style)`
- `checkForUpdate()` — checks `update_url` JSON (`{ version, notes, url, platforms: { "macos-arm64"|"macos-x86_64"|"macos-universal"|"windows-x86_64"|"linux-x86_64": { url, sha256 } } }`), returns `{ available, version, currentVersion, notes, url, sha256 }`, and fires `window` event `kumi:update` when a newer version is available (macOS also adds **Check for Updates…** in the App menu and checks silently 3 s after launch)
- `pickFile({ multiple, readText })`, `saveFile({ name, text })` (native dialogs on macOS/Linux/Windows; `<input type=file>` / download fallback on web)
- `storage.get(key)` / `set(key, val)` / `remove(key)` (persisted to `kv.txt` in app data on desktop so state survives ephemeral port restarts)
- `network.online()`
- `changeServer()` (`mode = "choose"`: shows the page that asks for a server; `false` in any other app, and absent in a browser)

Only the app's own pages reach the native side: never a frame inside one, a page with `sandbox = true`, or a host of `domains`. Somebody else's page cannot read `storage`, open files or change the server.

Views can trigger common native actions with zero JavaScript via HTML attributes (automatically loading `/_kumi/ui.js`):

```html
<button data-native-copy="{{ invoice.number }}" data-native-haptic="success">Copy #</button>
<a href="{{ share_url }}" data-native-share-title="{{ invoice.title }}" data-native-share-url="{{ share_url }}">Share</a>
<a href="https://example.com" data-native-open="https://example.com">Open externally</a>
```

Inside a desktop app, `<html>` receives classes `kumi-app kumi-desktop kumi-<platform>` (plus `kumi-dark` in dark mode), so CSS can tailor spacing for an inset titlebar or hide web-only chrome.

## Platform prerequisites

- **macOS**: Xcode Command Line Tools (`swiftc`). No Xcode GUI or Swift packages needed.
- **Linux**: `libwebkit2gtk-4.1-dev` (WebKitGTK) and standard Rust toolchain.
- **Windows**: Microsoft Edge WebView2 runtime (built into Windows 10/11) and Rust toolchain.
