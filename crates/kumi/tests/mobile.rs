//! The native app projects (`kumi mobile ios|android`): what is generated, what a second
//! run keeps, what `[mobile]` in kumi.toml may say, and a build of each project with the
//! platform's own tools where they are installed.
//!
//! A platform whose tools are missing is skipped, and says so on the terminal:
//! `mobile: skipped: xcodebuild not found`.
mod tmpkit;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

#[path = "clients/form.rs"]
mod form;

fn say(line: &str) {
    let _ = writeln!(std::io::stderr(), "mobile: {line}");
}

fn example() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/invoicing").canonicalize().unwrap()
}

fn kumi(args: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kumi")).args(args).output().expect("run kumi");
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

fn folder(name: &str) -> PathBuf {
    let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-mobile-{}-{name}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn run(dir: &Path, program: &str, args: &[&str]) -> Option<(bool, String)> {
    match tmpkit::tool(program).args(args).current_dir(dir).output() {
        Ok(out) => Some((out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => panic!("cannot run {program}: {e}"),
    }
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let (p, name) = (e.path(), e.file_name());
        if name.to_string_lossy().starts_with('.') || name == "mobile" || name == "clients" {
            continue;
        }
        match p.is_dir() {
            true => copy(&p, &to.join(&name)),
            false => drop(std::fs::copy(&p, to.join(&name)).unwrap()),
        }
    }
}

/// Every file under `dir`, as (path relative to it, bytes), in a fixed order.
fn files(dir: &Path) -> Vec<(String, Vec<u8>)> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).collect();
        entries.sort();
        for p in entries {
            match p.is_dir() {
                true => walk(root, &p, out),
                false => out.push((p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/"), std::fs::read(&p).unwrap())),
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out
}

fn generate(platform: &str, app: &Path, out: &Path) -> String {
    let (ok, text) = kumi(&["mobile", platform, "--dir", app.to_str().unwrap(), "--out", out.to_str().unwrap()]);
    assert!(ok && text.contains("kumi mobile: wrote"), "{text}");
    text
}

/// The example with another `[mobile]` table (or none).
fn app_with(name: &str, mobile: &str) -> PathBuf {
    let dir = folder(name);
    copy(&example(), &dir);
    let toml = std::fs::read_to_string(dir.join("kumi.toml")).unwrap();
    let (before, rest) = toml.split_once("[mobile]").expect("the example has a [mobile] table");
    let after = rest.split_once("\n[").map(|(_, r)| format!("[{r}")).unwrap_or_default();
    std::fs::write(dir.join("kumi.toml"), format!("{before}{mobile}\n{after}")).unwrap();
    dir
}

#[test]
fn ios_the_project_holds_the_routes_the_tabs_and_the_client() {
    let (a, b) = (folder("ios-a"), folder("ios-b"));
    let said = generate("ios", &example(), &a);
    assert!(said.contains("Invoicing (com.example.invoicing)") && said.contains("2 tabs, 7 pages"), "{said}");
    generate("ios", &example(), &b);
    assert!(files(&a) == files(&b), "two runs over the same app differ");
    let names: Vec<String> = files(&a).into_iter().map(|(n, _)| n).collect();
    assert_eq!(
        names,
        [
            "App/App.swift",
            "App/Generated/Bridge.swift",
            "App/Generated/Client.swift",
            "App/Generated/Routes.swift",
            "App/Generated/Shell.swift",
            "App/Screens.swift",
            "Info.plist",
            "Invoicing.xcodeproj/project.pbxproj"
        ]
    );
    let routes = std::fs::read_to_string(a.join("App/Generated/Routes.swift")).unwrap();
    for part in [
        r#"Tab(title: "Invoices", icon: "doc.text", page: .invoicesList),"#,
        r#"Tab(title: "Customers", icon: "person.2", page: .customersList),"#,
        r#"static let loginPath: String? = "/login""#,
        "case invoicesShow(InvoicesShowInput)",
        r#"if parts.count == 2, parts[0] == "invoices", let p_id = Int(parts[1]) {"#,
        "return .invoicesShow(InvoicesShowInput(id: p_id))",
        r#"case .invoicesShow(let input): return KumiClient.target("/invoices/\(input.id)", [])"#,
    ] {
        assert!(routes.contains(part), "Routes.swift lacks `{part}`:\n{routes}");
    }
    // Actions and jobs are not pages.
    assert!(!routes.contains("invoicesAddLine") && !routes.contains("billing"), "{routes}");
    let project = std::fs::read_to_string(a.join("Invoicing.xcodeproj/project.pbxproj")).unwrap();
    assert!(project.contains(r#"PRODUCT_BUNDLE_IDENTIFIER = "com.example.invoicing";"#) && !project.contains("{{"), "{project}");

    // A second run writes the generated files again and leaves the author's files alone.
    std::fs::write(a.join("App/Screens.swift"), "// mine\n").unwrap();
    std::fs::write(a.join("App/Generated/Routes.swift"), "// stale\n").unwrap();
    let said = generate("ios", &example(), &a);
    assert!(said.contains("kept as they are (yours): App/App.swift, App/Screens.swift, Info.plist, Invoicing.xcodeproj/project.pbxproj"), "{said}");
    assert_eq!(std::fs::read_to_string(a.join("App/Screens.swift")).unwrap(), "// mine\n");
    assert_eq!(std::fs::read_to_string(a.join("App/Generated/Routes.swift")).unwrap(), routes);
    for dir in [a, b] {
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn what_mobile_in_kumi_toml_may_say() {
    // Nothing at all: one stack that starts at the page at `GET /`.
    let app = app_with("cfg-none", "");
    let out = folder("cfg-none-out");
    let said = generate("ios", &app, &out);
    assert!(said.contains("Invoicing (com.example.invoicing) · one stack, 7 pages · server http://127.0.0.1:8080"), "{said}");
    let routes = std::fs::read_to_string(out.join("App/Generated/Routes.swift")).unwrap();
    assert!(routes.contains("static let tabs: [Tab] = [\n    ]") && routes.contains("static let start: Page = .invoicesList"), "{routes}");
    // The short form of a tab takes its title from the page.
    let app = app_with("cfg-short", "[mobile]\nurl = \"https://invoicing.example/\"\ntabs = [\"invoices/list\", \"customers/list\"]");
    generate("ios", &app, &out);
    let routes = std::fs::read_to_string(out.join("App/Generated/Routes.swift")).unwrap();
    assert!(
        routes.contains(r#"Tab(title: "Customers", icon: "circle.grid.2x2", page: .customersList),"#)
            && routes.contains(r#"static let baseURL = "https://invoicing.example""#),
        "{routes}"
    );
    // What it may not say, each with what to write instead.
    for (mobile, problem, fix) in [
        ("[mobile]\ntabs = [\"invoices/list\", \"invoices/nope\"]", "tab `invoices/nope` is not a script of this app", "the pages that can be tabs are"),
        ("[mobile]\ntabs = [\"invoices/list\", \"invoices/show\"]", "tab `invoices/show` needs input", "customers/list, invoices/list"),
        ("[mobile]\ntabs = [\"invoices/list\", \"invoices/create\"]", "tab `invoices/create` is not a page", "a tab shows a page"),
        ("[mobile]\ntabs = [\"invoices/list\"]", "lists 1 tab", "two to five tabs"),
        ("[mobile]\ntabs = [\"invoices/list\", \"invoices/list\"]", "listed twice", "list each page once"),
        ("[mobile]\ntab = [\"invoices/list\"]", "unknown key `tab`", "the keys are name, id, url, tabs"),
        ("[mobile]\nid = \"invoicing\"", "id `invoicing` cannot be used", "com.yourcompany.appname"),
        ("[mobile]\nurl = \"invoicing.example\"", "is not an address the app can use", "https://app.example.com"),
        ("[mobile]\nname = \"Invoi\\\"cing\"", "cannot be used", "letters, digits, spaces"),
    ] {
        let app = app_with("cfg-bad", mobile);
        for platform in ["ios", "android"] {
            let (ok, said) = kumi(&["mobile", platform, "--dir", app.to_str().unwrap(), "--out", out.to_str().unwrap()]);
            assert!(!ok && said.contains("kumi.toml: [mobile]") && said.contains(problem) && said.contains("fix:") && said.contains(fix), "{mobile}\n{said}");
        }
    }
    // The table does not get in the way of anything else.
    let (ok, said) = kumi(&["check", "--dir", app_with("cfg-check", "[mobile]\ntabs = [\"invoices/list\", \"customers/list\"]").to_str().unwrap()]);
    assert!(ok && said.contains("kumi check: ok"), "{said}");
    let (ok, said) = kumi(&["mobile", "windows", "--dir", example().to_str().unwrap()]);
    assert!(!ok && said.contains("unknown platform `windows`"), "{said}");
    for name in ["cfg-none", "cfg-none-out", "cfg-short", "cfg-bad", "cfg-check"] {
        let _ = std::fs::remove_dir_all(std::env::temp_dir().join(format!("kumi-mobile-{}-{name}", std::process::id())));
    }
}

#[test]
fn ios_project_builds_for_the_simulator() {
    let sdk = run(&std::env::temp_dir(), "xcodebuild", &["-showsdks"]);
    if !sdk.as_ref().is_some_and(|(ok, out)| *ok && out.contains("iphonesimulator")) {
        say("skipped: xcodebuild with an iOS simulator SDK not found (the iOS project was not built)");
        return;
    }
    let dir = folder("ios-build");
    generate("ios", &example(), &dir);
    let derived = folder("ios-build-derived");
    let build = |what: &str| {
        let (ok, out) = run(
            &dir,
            "xcodebuild",
            &[
                "-project",
                "Invoicing.xcodeproj",
                "-scheme",
                "Invoicing",
                "-sdk",
                "iphonesimulator",
                "-configuration",
                "Debug",
                "-destination",
                "generic/platform=iOS Simulator",
                "-derivedDataPath",
                derived.to_str().unwrap(),
                "-jobs",
                "4",
                "CODE_SIGNING_ALLOWED=NO",
                "build",
            ],
        )
        .unwrap();
        let errors: Vec<&str> = out.lines().filter(|l| l.contains("error:")).collect();
        assert!(
            ok && out.contains("** BUILD SUCCEEDED **"),
            "xcodebuild does not build {what}:\n{}\n{}",
            errors.join("\n"),
            &out[out.len().saturating_sub(3000)..]
        );
        // The generated code is to build without a warning of its own.
        let warnings: Vec<&str> = out.lines().filter(|l| l.contains(".swift:") && l.contains("warning:")).collect();
        assert!(warnings.is_empty(), "{what} builds with warnings:\n{}", warnings.join("\n"));
    };
    build("the generated project");
    assert!(derived.join("Build/Products/Debug-iphonesimulator/Invoicing.app/Invoicing").exists(), "no app came out of the build");
    // The documented way to replace one page with a native screen that uses the typed client.
    std::fs::copy(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/mobile/Screens.swift"), dir.join("App/Screens.swift")).unwrap();
    build("the project with a native screen in place of customers/list");
    say("ios: xcodebuild built the generated project for the simulator, as generated and with a native screen in place of one page");
    for d in [dir, derived] {
        let _ = std::fs::remove_dir_all(d);
    }
}

#[test]
fn android_the_project_holds_the_routes_the_tabs_and_the_client() {
    let (a, b) = (folder("android-a"), folder("android-b"));
    let said = generate("android", &example(), &a);
    assert!(said.contains("Invoicing (com.example.invoicing)") && said.contains("2 tabs, 7 pages") && said.contains("http://10.0.2.2:8080"), "{said}");
    generate("android", &example(), &b);
    assert!(files(&a) == files(&b), "two runs over the same app differ");
    let names: Vec<String> = files(&a).into_iter().map(|(n, _)| n).collect();
    assert_eq!(
        names,
        [
            "app/build.gradle.kts",
            "app/src/main/AndroidManifest.xml",
            "app/src/main/java/com/example/invoicing/MainActivity.kt",
            "app/src/main/java/com/example/invoicing/Screens.kt",
            "app/src/main/java/com/example/invoicing/generated/Bridge.kt",
            "app/src/main/java/com/example/invoicing/generated/Routes.kt",
            "app/src/main/java/com/example/invoicing/generated/ServerPicker.kt",
            "app/src/main/java/com/example/invoicing/generated/Shell.kt",
            "app/src/main/java/kumi/client/Client.kt",
            "build.gradle.kts",
            "gradle/wrapper/gradle-wrapper.properties",
            "gradle.properties",
            "settings.gradle.kts",
        ]
    );
    let src = a.join("app/src/main/java/com/example/invoicing");
    let routes = std::fs::read_to_string(src.join("generated/Routes.kt")).unwrap();
    for part in [
        "package com.example.invoicing",
        r#"Tab("Invoices", "☰", null, Page.InvoicesList),"#,
        r#"Tab("Customers", "☺", null, Page.CustomersList),"#,
        // The emulator's way to the machine it runs on.
        r#"const val baseUrl = "http://10.0.2.2:8080""#,
        r#"val loginPath: String? = "/login""#,
        "data class InvoicesShow(val input: InvoicesShowInput) : Page() {",
        r#"override val path: String get() = "/invoices/${input.id}""#,
        r#"if (parts.size == 2 && parts[0] == "invoices") {"#,
        "if (p_id != null) return InvoicesShow(InvoicesShowInput(id = p_id))",
    ] {
        assert!(routes.contains(part), "Routes.kt lacks `{part}`:\n{routes}");
    }
    assert!(!routes.contains("InvoicesAddLine") && !routes.contains("Billing"), "{routes}");
    // A form's file field can be filled: the shell answers a file input with the system's picker.
    let shell = std::fs::read_to_string(src.join("generated/Shell.kt")).unwrap();
    assert!(
        shell.contains("override fun onShowFileChooser(") && shell.contains("picker.launch(params.createIntent())"),
        "Shell.kt opens no picker for a file input"
    );
    // No compiler is asked here: every Kotlin file is at least well formed, and nothing of a template is left.
    for (name, bytes) in files(&a) {
        let text = String::from_utf8(bytes).unwrap();
        assert!(!text.contains("{{"), "{name} still holds a placeholder");
        if let (true, Err(e)) = (name.ends_with(".kt") || name.ends_with(".kts"), form::balanced(&text)) {
            panic!("{name} is malformed: {e}");
        }
    }
    let manifest = std::fs::read_to_string(a.join("app/src/main/AndroidManifest.xml")).unwrap();
    assert!(manifest.contains(r#"android:label="Invoicing""#) && manifest.contains(r#"android:usesCleartextTraffic="true""#), "{manifest}");
    let gradle = std::fs::read_to_string(a.join("app/build.gradle.kts")).unwrap();
    assert!(gradle.contains(r#"applicationId = "com.example.invoicing""#), "{gradle}");
    // No libraries beyond AndroidX.
    let libraries: Vec<&str> = gradle.lines().filter(|l| l.trim_start().starts_with("implementation(")).collect();
    assert!(libraries.len() == 3 && libraries.iter().all(|l| l.contains("\"androidx.")), "{libraries:?}");

    // A second run writes the generated files again and leaves the author's files alone.
    std::fs::write(src.join("Screens.kt"), "// mine\n").unwrap();
    std::fs::write(src.join("generated/Routes.kt"), "// stale\n").unwrap();
    let said = generate("android", &example(), &a);
    assert!(said.contains("kept as they are (yours):") && said.contains("Screens.kt") && said.contains("app/build.gradle.kts"), "{said}");
    assert_eq!(std::fs::read_to_string(src.join("Screens.kt")).unwrap(), "// mine\n");
    assert_eq!(std::fs::read_to_string(src.join("generated/Routes.kt")).unwrap(), routes);
    // A server on https needs no leave to speak plain http.
    let app = app_with("android-https", "[mobile]\nurl = \"https://invoicing.example\"\ntabs = [\"invoices/list\", \"customers/list\"]");
    let out = folder("android-https-out");
    generate("android", &app, &out);
    assert!(!std::fs::read_to_string(out.join("app/src/main/AndroidManifest.xml")).unwrap().contains("usesCleartextTraffic"));
    for dir in [a, b, out, app] {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// The example with one more page, which takes every kind of input a page can take: text and
/// a number in its path, and in its query string numbers, texts, flags, a date, a time and
/// lists, required and optional. The example's own pages take a number in the path and nothing else.
fn app_with_every_input(name: &str) -> PathBuf {
    let dir = folder(name);
    copy(&example(), &dir);
    let script = dir.join("scripts/things/find");
    std::fs::create_dir_all(&script).unwrap();
    std::fs::write(
        script.join("spec.toml"),
        r#"kind = "page"
route = "GET /things/:kind/:id"
actor = "user"
title = "Things"
doc = "A page that takes every kind of input a page can take."

[input]
kind = { type = "text", min = 1, max = 40 }
id = { type = "int", min = 1 }
n = { type = "int", min = 0 }
m = { type = "int", optional = true }
q = { type = "text", max = 40 }
r = { type = "text", max = 40, optional = true }
on = "bool"
off = "bool?"
day = "date"
since = "date?"
at = "datetime?"
ids = { type = "list:int", max_items = 10 }
tags = { type = "list:text", max_items = 5, max = 20 }

[output]
n = "int"

[effects]

[[example]]
name = "answers"
actor = { id = 7, role = "user" }
input = { kind = "a", id = 1, n = 2, q = "x", on = true, day = "2027-01-02" }
ok = { n = 2 }
"#,
    )
    .unwrap();
    std::fs::write(
        script.join("body.rs"),
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let _ = cx;\n    Ok(Output { n: input.n })\n}\n",
    )
    .unwrap();
    std::fs::write(script.join("view.html"), "<p>{{ n }}</p>\n").unwrap();
    dir
}

/// What the route table says for such a page, as text: checked on every machine. The Gradle
/// test below compiles it.
#[test]
fn android_a_page_with_every_kind_of_input_has_its_route() {
    let app = app_with_every_input("android-inputs");
    let (ok, said) = kumi(&["check", "--dir", app.to_str().unwrap()]);
    assert!(ok, "{said}");
    let out = folder("android-inputs-out");
    generate("android", &app, &out);
    let routes = std::fs::read_to_string(out.join("app/src/main/java/com/example/invoicing/generated/Routes.kt")).unwrap();
    if let Err(e) = form::balanced(&routes) {
        panic!("Routes.kt is malformed: {e}");
    }
    for part in [
        "data class ThingsFind(val input: ThingsFindInput) : Page() {",
        // The address: the path's text percent-encoded, every other field in the query string, a list as one pair per item.
        r#"KumiClient.target("/things/${KumiClient.enc(input.kind)}/${input.id}", listOf<Pair<String, String?>>("n" to input.n.toString(), "m" to input.m?.toString(), "q" to input.q, "r" to input.r, "on" to input.on.toString(), "off" to input.off?.toString(), "day" to input.day, "since" to input.since, "at" to input.at) + input.ids.map { "ids" to it.toString() } + input.tags.map { "tags" to it })"#,
        // An address read back: what must be there is asked for, and a list in a link is not read.
        r#"if (parts.size == 3 && parts[0] == "things") {"#,
        "if (p_id != null && p_n != null && p_q != null && p_day != null) return ThingsFind(ThingsFindInput(kind = p_kind, id = p_id, n = p_n,",
        r#"on = flag(uri.getQueryParameter("on")), off = uri.getQueryParameter("off")?.let { flag(it) }, day = p_day, since = uri.getQueryParameter("since"), at = uri.getQueryParameter("at"), ids = emptyList(), tags = emptyList()))"#,
    ] {
        assert!(routes.contains(part), "Routes.kt lacks `{part}`:\n{routes}");
    }
    for dir in [app, out] {
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn android_project_builds_with_gradle() {
    let home = std::env::var("HOME").unwrap_or_default();
    let sdk = ["ANDROID_HOME", "ANDROID_SDK_ROOT"]
        .iter()
        .filter_map(|k| std::env::var(k).ok())
        .chain([format!("{home}/Library/Android/sdk"), format!("{home}/Android/Sdk")])
        .find(|p| Path::new(p).join("platforms").is_dir());
    // Gradle: the one `KUMI_GRADLE` names (the path of a `gradle`), else the one on the PATH.
    let named = std::env::var("KUMI_GRADLE").ok().filter(|g| !g.is_empty());
    let gradle = named.clone().unwrap_or_else(|| "gradle".to_string());
    let version = run(&std::env::temp_dir(), &gradle, &["--version"])
        .filter(|(ok, _)| *ok)
        .and_then(|(_, out)| out.lines().find_map(|l| l.strip_prefix("Gradle ").map(|v| v.trim().to_string())));
    if let (Some(g), None) = (&named, &version) {
        panic!("KUMI_GRADLE names `{g}`, which does not run as Gradle");
    }
    let (Some(sdk), Some(version)) = (sdk, version) else {
        say(
            "skipped: an Android SDK and gradle not found (the Android project was generated and checked for form, but NOT built; KUMI_GRADLE=<path of a gradle> names one that is not on the PATH, ANDROID_HOME the SDK)",
        );
        return;
    };
    // The Android Gradle plugin the project names refuses an older Gradle than this.
    let number = |v: &str| -> (u32, u32) {
        let mut parts = v.split('.').map(|p| p.parse().unwrap_or(0));
        (parts.next().unwrap_or(0), parts.next().unwrap_or(0))
    };
    if number(&version) < (9, 6) {
        say(&format!("skipped: gradle {version} found, and the Android project needs Gradle 9.6 or newer (it was NOT built)"));
        return;
    }
    let dir = folder("android-build");
    generate("android", &example(), &dir);
    std::fs::write(dir.join("local.properties"), format!("sdk.dir={sdk}\n")).unwrap();
    let build = |what: &str| {
        let (ok, out) = run(&dir, &gradle, &["--no-daemon", "--max-workers", "2", "--console", "plain", "assembleDebug"]).unwrap();
        assert!(ok && out.contains("BUILD SUCCESSFUL"), "gradle does not build {what}:\n{}", &out[out.len().saturating_sub(4000)..]);
        // The generated code is to build without a warning of its own.
        let warnings: Vec<&str> = out.lines().filter(|l| l.starts_with("w: ") || (l.contains(".kt:") && l.contains("warning:"))).collect();
        assert!(warnings.is_empty(), "{what} builds with warnings:\n{}", warnings.join("\n"));
    };
    build("the generated project");
    assert!(dir.join("app/build/outputs/apk/debug/app-debug.apk").exists(), "no apk came out of the build");
    // The documented way to replace one page with a native screen that uses the typed client.
    std::fs::copy(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/mobile/Screens.kt"), dir.join("app/src/main/java/com/example/invoicing/Screens.kt"))
        .unwrap();
    build("the project with a native screen in place of customers/list");
    // The route table of a page with every kind of input: compiled, which the example's pages do not ask of it.
    let app = app_with_every_input("android-build-inputs");
    let wide = folder("android-build-inputs-out");
    generate("android", &app, &wide);
    std::fs::write(wide.join("local.properties"), format!("sdk.dir={sdk}\n")).unwrap();
    let (ok, out) = run(&wide, &gradle, &["--no-daemon", "--max-workers", "2", "--console", "plain", ":app:compileDebugKotlin"]).unwrap();
    assert!(
        ok && out.contains("BUILD SUCCESSFUL"),
        "gradle does not compile the project of an app whose page takes every kind of input:\n{}",
        &out[out.len().saturating_sub(4000)..]
    );
    let warnings: Vec<&str> = out.lines().filter(|l| l.starts_with("w: ") || (l.contains(".kt:") && l.contains("warning:"))).collect();
    assert!(warnings.is_empty(), "the project of an app whose page takes every kind of input compiles with warnings:\n{}", warnings.join("\n"));
    say(&format!(
        "android: gradle {version} built the generated project (assembleDebug), as generated and with a native screen in place of one page, and compiled the project of an app whose page takes every kind of input"
    ));
    for dir in [dir, app, wide] {
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn mobile_v2_bridge_deeplinks_darkmode_and_offline() {
    let app = app_with(
        "v2-cfg",
        r##"[mobile]
name = "Invoicing"
id = "com.example.invoicing"
url = "https://invoicing.example"
scheme = "invoicing"
domains = ["invoicing.example"]
accent = "#10B981"
appearance = "dark"
push = true
biometrics = true
offline = true
tabs = [
    { page = "invoices/list", title = "Invoices", icon = "doc.text", android_icon = "doc" },
    { page = "customers/list", title = "Customers", icon = "person.2", android_icon = "users" },
]"##,
    );
    let ios_out = folder("v2-ios");
    let and_out = folder("v2-android");
    generate("ios", &app, &ios_out);
    generate("android", &app, &and_out);

    let ios_routes = std::fs::read_to_string(ios_out.join("App/Generated/Routes.swift")).unwrap();
    for part in [
        r#"static let scheme: String? = "invoicing""#,
        r#"static let domains: [String] = ["invoicing.example"]"#,
        "static let colorScheme: ColorScheme? = Optional(ColorScheme.dark)",
        "static let push = true",
        "static let biometrics = true",
        "static let offline = true",
    ] {
        assert!(ios_routes.contains(part), "iOS Routes.swift lacks `{part}`:\n{ios_routes}");
    }
    let plist = std::fs::read_to_string(ios_out.join("Info.plist")).unwrap();
    assert!(plist.contains("<string>invoicing</string>") && plist.contains("NSFaceIDUsageDescription"), "{plist}");
    let ios_shell = std::fs::read_to_string(ios_out.join("App/Generated/Shell.swift")).unwrap();
    assert!(
        ios_shell.contains("NWPathMonitor")
            && ios_shell.contains("OfflineCache")
            && ios_shell.contains("KumiAppDelegate")
            && ios_shell.contains("handleDeepLink")
            && ios_shell.contains("selectTabForDeepLink")
            && ios_shell.contains("color-scheme")
            && ios_shell.contains("WKUIDelegate")
            && ios_shell.contains("WKDownloadDelegate"),
        "iOS Shell.swift missing hardened features"
    );

    let and_manifest = std::fs::read_to_string(and_out.join("app/src/main/AndroidManifest.xml")).unwrap();
    assert!(
        and_manifest.contains("ACCESS_NETWORK_STATE")
            && and_manifest.contains(r#"android:scheme="invoicing""#)
            && and_manifest.contains(r#"android:host="invoicing.example""#),
        "{and_manifest}"
    );
    let and_shell = std::fs::read_to_string(and_out.join("app/src/main/java/com/example/invoicing/generated/Shell.kt")).unwrap();
    assert!(
        and_shell.contains("isDarkMode")
            && and_shell.contains("OfflineCache")
            && and_shell.contains("onJsAlert")
            && and_shell.contains("ConnectivityManager.NetworkCallback")
            && and_shell.contains("setDownloadListener")
            && and_shell.contains("handleDeepLink")
            && and_shell.contains("selectTabForDeepLink"),
        "Android Shell.kt missing hardened features"
    );
    let and_bridge = std::fs::read_to_string(and_out.join("app/src/main/java/com/example/invoicing/generated/Bridge.kt")).unwrap();
    assert!(and_bridge.contains("window.kumiNative") && and_bridge.contains("ClipboardManager") && and_bridge.contains("NotificationManager"), "{and_bridge}");

    // Bad v2 config keys give clear fix messages.
    let bad_out = folder("v2-bad-out");
    for (mobile, msg) in [
        ("[mobile]\nscheme = \"https\"", "custom URL scheme"),
        ("[mobile]\ndomains = [\"not a domain\"]", "not a valid hostname"),
        ("[mobile]\naccent = \"green\"", "not a hex color"),
        ("[mobile]\nappearance = \"sepia\"", "unknown appearance"),
    ] {
        let bad = app_with("v2-bad", mobile);
        let (ok, said) = kumi(&["mobile", "ios", "--dir", bad.to_str().unwrap(), "--out", bad_out.to_str().unwrap()]);
        assert!(!ok && said.contains(msg) && said.contains("fix:"), "{mobile}\n{said}");
    }

    for d in [app, ios_out, and_out, bad_out] {
        let _ = std::fs::remove_dir_all(d);
    }
    let _ = std::fs::remove_dir_all(std::env::temp_dir().join(format!("kumi-mobile-{}-v2-bad", std::process::id())));
}
