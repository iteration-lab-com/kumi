//! Hardening tests for the generated TypeScript, Swift, and Kotlin clients:
//! - `fileUrl` / `fileURL`, path-parameter traversal rejection (`..`, `/`, `%2f`, `%2e%2e`, `\`),
//!   special-character query/path encoding (`#`, `?`, `&`, `%`, `+`, spaces, Danish UTF-8, emoji),
//!   and base URL trailing-slash normalization.
//! - Auth & token rotation, `getToken` 401 single-retry, `AbortSignal` cancellation in TS,
//!   and safe non-JSON 502/503/413/429 & malformed 200 error decoding.
//! - Optional lists (`list:text?`, `list:int?`), `nullable = true` tri-state inputs, `201`/`204`
//!   success statuses, floats/ints (`Number.isSafeInteger` including GET path params), dates/datetimes/
//!   uuids/json, base64 file uploads, reserved keywords (`default`/`class`/`delete`/`repeat`/`init`/
//!   `object`/`val`/`when`/`fun`), `param` wire-name remapping (`hub.mode`, `in`, `type`), and
//!   `KumiClient` method-name collision avoidance (`set/token`, `file/url`).
//! - Live WebSocket & SSE subscription hardening: reconnect backoff without permanent SSE fallback,
//!   malformed JSON frames (`{broken`, `null`), concurrent 401 refresh coalescing, auth close codes
//!   (`4401`/`4403`/`1008`) + resume on `setToken`, reader cancellation, and ignoring stale patches
//!   after unsubscribe / `close()`.
use crate::form;
use crate::pgkit;
use pgkit::*;
use std::path::Path;

fn run(dir: &Path, program: &str, args: &[&str]) -> Option<(bool, String)> {
    match tool(program).args(args).current_dir(dir).output() {
        Ok(out) => Some((out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => panic!("cannot run {program}: {e}"),
    }
}

fn has(program: &str, arg: &str) -> bool {
    run(&std::env::temp_dir(), program, &[arg]).is_some_and(|(ok, _)| ok)
}

fn generate(dir: &Path, lang: &str, out: &Path) -> String {
    let (ok, said) = kumi(dir, &["client", lang, "--out", out.to_str().unwrap()]);
    assert!(ok && said.contains("kumi client: wrote"), "{said}");
    let file = std::fs::read_dir(out).unwrap().flatten().map(|e| e.path()).find(|p| p.is_file()).expect("a generated file");
    std::fs::read_to_string(file).unwrap()
}

fn typecheck_ts(out: &Path) {
    std::fs::write(
        out.join("tsconfig.json"),
        r#"{ "compilerOptions": { "strict": true, "noUnusedLocals": true, "noEmit": true, "target": "es2022", "module": "esnext", "moduleResolution": "bundler", "lib": ["es2022", "dom"], "noUncheckedIndexedAccess": true, "exactOptionalPropertyTypes": true, "noImplicitReturns": true, "skipLibCheck": true, "types": [] }, "files": ["client.ts", "scenario.ts"] }"#,
    )
    .unwrap();
    let bun = has("bun", "--version");
    let tsc: Option<(&str, Vec<&str>)> = if has("tsc", "--version") {
        Some(("tsc", vec!["-p", "."]))
    } else if bun && run(out, "bun", &["x", "--package", "typescript", "tsc", "--version"]).is_some_and(|(ok, _)| ok) {
        Some(("bun", vec!["x", "--package", "typescript", "tsc", "-p", "."]))
    } else {
        None
    };
    let (program, args) = tsc.expect("tsc (or bun x --package typescript tsc) must be available to type-check client.ts");
    let (ok, said) = run(out, program, &args).unwrap();
    assert!(ok, "tsc --strict failed on generated client + scenario:\n{said}");
}

fn build_edge_app(dir: &Path) {
    write(dir, "kumi.toml", "name = \"edge\"\n");
    write(dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY, slug TEXT NOT NULL, note TEXT);\n");

    // 1. Live GET page with path param, optional lists, json, float, bool, date, uuid, and special chars.
    script(
        dir,
        "items/inspect",
        r#"kind = "page"
route = "GET /items/:slug"
format = "json"
actor = "public"
live = true

[input]
slug = { type = "text", min = 1, max = 100 }
q = { type = "text?", max = 200 }
tags = { type = "list:text?", max_items = 10, max = 80 }
nums = { type = "list:int?", max_items = 10 }
meta = "json?"
min_score = "float?"
flag = "bool?"
since = "date?"
ext = "uuid?"

[output]
slug = "text"
q = "text?"
has_tags = "bool"
tags = "list:text"
has_nums = "bool"
nums = "list:int"
meta = "json?"
min_score = "float?"
flag = "bool?"
since = "date?"
ext = "uuid?"

[effects]
read = ["items"]

[query.count]
sql = "SELECT COUNT(*) FROM items"
returns = "scalar:int"
allow_scan = true

[[example]]
name = "defaults"
input = { slug = "ops" }
ok = { slug = "ops", has_tags = false, tags = [], has_nums = false, nums = [] }
"#,
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx.db.count()?;
    let has_tags = input.tags.is_some();
    let tags = input.tags.unwrap_or_default();
    let has_nums = input.nums.is_some();
    let nums = input.nums.unwrap_or_default();
    Ok(Output {
        slug: input.slug,
        q: input.q,
        has_tags,
        tags,
        has_nums,
        nums,
        meta: input.meta,
        min_score: input.min_score,
        flag: input.flag,
        since: input.since,
        ext: input.ext,
    })
}
"#,
    );

    // 2. GET page with ONLY an optional list query param (tests Swift empty-items list query typing) and int path param.
    script(
        dir,
        "items/by_id",
        r#"kind = "page"
route = "GET /by-id/:id"
format = "json"
actor = "public"

[input]
id = { type = "int", min = 1 }
labels = { type = "list:text?", max_items = 10, max = 40 }

[output]
id = "int"
labels = "list:text"

[effects]

[[example]]
name = "by id"
input = { id = 7 }
ok = { id = 7, labels = [] }
"#,
        r#"pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> {
    Ok(Output { id: input.id, labels: input.labels.unwrap_or_default() })
}
"#,
    );

    // 3. POST action returning 201 Created, with optional lists, nullable tri-state, file, float, uuid, json,
    //    reserved keyword fields (TS/Swift/Kotlin), nested struct with reserved keywords, and `param` wire renames!
    script(
        dir,
        "items/create",
        r#"kind = "action"
route = "POST /items"
actor = "public"
status = 201

[types.Meta]
default = { type = "text", max = 40 }
class = { type = "text", max = 40 }
repeat = "int"
object = { type = "text?", max = 40 }
when = { type = "text?", max = 40 }
kind_val = { type = "text?", max = 40, param = "type" }

[input]
default = { type = "text", min = 1, max = 80 }
class = { type = "text", min = 1, max = 40 }
delete = { type = "text?", max = 40 }
repeat = "int"
init = { type = "text?", max = 40 }
object = { type = "text?", max = 40 }
val = "int?"
when = { type = "text?", max = 40 }
fun = "bool?"
in_val = { type = "text?", max = 40, param = "in" }
hub_mode = { type = "text?", max = 40, param = "hub.mode" }
labels = { type = "list:text?", max_items = 10, max = 80 }
ids = { type = "list:int?", max_items = 10 }
due = { type = "date?", nullable = true }
at = "datetime?"
uid = "uuid?"
score = "float"
extra = "json?"
nested = "Meta?"
doc = { type = "file?", max_bytes = 50000 }

[output]
default = "text"
class = "text"
delete = "text?"
repeat = "int"
init = "text?"
object = "text?"
val = "int?"
when = "text?"
fun = "bool?"
in_val = { type = "text?", param = "in" }
hub_mode = { type = "text?", param = "hub.mode" }
labels_state = "text"
labels = "list:text"
ids_state = "text"
ids = "list:int"
due_state = "text"
due = "date?"
at = "datetime?"
uid = "uuid?"
score = "float"
extra = "json?"
nested = "Meta?"
doc_name = "text?"
doc_len = "int?"

[errors]
default = 409

[effects]

[[example]]
name = "creates with reserved keyword fields and 201"
input = { default = "ok", class = "tier1", repeat = 2, score = 1.5 }
ok = { default = "ok", class = "tier1", repeat = 2, labels_state = "omitted", ids_state = "omitted", due_state = "omitted", score = 1.5 }

[[example]]
name = "conflict returns declared error default"
input = { default = "conflict", class = "tier1", repeat = 1, score = 1.0 }
err = "default"
"#,
        r#"pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> {
    if input.default == "conflict" {
        return Err(Error::Default);
    }
    let (labels_state, labels) = match input.labels {
        None => ("omitted".to_string(), Vec::new()),
        Some(v) if v.is_empty() => ("empty".to_string(), v),
        Some(v) => ("present".to_string(), v),
    };
    let (ids_state, ids) = match input.ids {
        None => ("omitted".to_string(), Vec::new()),
        Some(v) if v.is_empty() => ("empty".to_string(), v),
        Some(v) => ("present".to_string(), v),
    };
    let (due_state, due) = match input.due {
        None => ("omitted".to_string(), None),
        Some(None) => ("null".to_string(), None),
        Some(Some(d)) => ("value".to_string(), Some(d)),
    };
    let (doc_name, doc_len) = match input.doc {
        Some(f) => (Some(f.name), Some(f.size)),
        None => (None, None),
    };
    Ok(Output {
        default: input.default,
        class: input.class,
        delete: input.delete,
        repeat: input.repeat,
        init: input.init,
        object: input.object,
        val: input.val,
        when: input.when,
        fun: input.fun,
        in_val: input.in_val,
        hub_mode: input.hub_mode,
        labels_state,
        labels,
        ids_state,
        ids,
        due_state,
        due,
        at: input.at,
        uid: input.uid,
        score: input.score,
        extra: input.extra,
        nested: input.nested,
        doc_name,
        doc_len,
    })
}
"#,
    );

    // 4. DELETE action returning 204 No Content (empty output).
    script(
        dir,
        "items/remove",
        r#"kind = "action"
route = "DELETE /items/:id"
actor = "public"
status = 204

[input]
id = { type = "int", min = 1 }

[output]

[effects]

[[example]]
name = "deletes cleanly"
input = { id = 1 }
ok = {}
"#,
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output {})\n}\n",
    );

    // 5. Scripts whose camelCase names collide with KumiClient members (`set/token`, `file/url`).
    script(
        dir,
        "set/token",
        r#"kind = "action"
route = "POST /custom-token"
actor = "public"

[input]
label = { type = "text", min = 1, max = 40 }

[output]
label = "text"

[effects]

[[example]]
name = "echoes label"
input = { label = "hi" }
ok = { label = "hi" }
"#,
        "pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    Ok(Output { label: input.label })\n}\n",
    );

    script(
        dir,
        "file/url",
        r#"kind = "page"
route = "GET /custom-file-url"
format = "json"
actor = "public"

[input]
hub_mode = { type = "text?", max = 40, param = "hub.mode" }

[output]
mode = "text?"

[effects]

[[example]]
name = "echoes mode"
input = {}
ok = {}
"#,
        "pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    Ok(Output { mode: input.hub_mode })\n}\n",
    );
}

#[test]
fn clients_edge_cases_types_encoding_keywords_and_live_ts() {
    let dir = tmp("client-hardening-edge-app");
    build_edge_app(&dir);

    let (ok, out) = kumi(&dir, &["test", "--quick"]);
    assert!(ok, "quick test failed:\n{out}");

    let ts_out = tmp("client-hardening-edge-ts");
    let swift_out = tmp("client-hardening-edge-swift");
    let kt_out = tmp("client-hardening-edge-kt");
    for d in [&ts_out, &swift_out, &kt_out] {
        std::fs::create_dir_all(d).unwrap();
    }

    let ts = generate(&dir, "ts", &ts_out);
    let swift = generate(&dir, "swift", &swift_out);
    let kt = generate(&dir, "kotlin", &kt_out);

    // --- Swift structural & Swift 6 hygiene checks ---
    for holds in [
        "private static let urlAllowed = CharacterSet(charactersIn: \"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~\")",
        "static func badSegment(_ raw: Substring) -> Bool",
        "public func fileURL(_ path: String) -> String",
        "public var apiKey: String?",
        "public func setToken(_ token: String?)",
        "public func setTokenProvider(_ getToken: (@Sendable () async -> String?)?)",
        "getToken: (@Sendable () async -> String?)? = nil",
        "if http.statusCode == 401 && hasTokenProvider()",
        "if (200..<300).contains(status)",
        "let payload = (status == 204 && data.isEmpty) ? Data(\"{}\".utf8) : data",
        "private func json<T: Encodable>(_ input: T) throws(KumiFailure) -> Data",
        "filename*=utf-8''\", options: .caseInsensitive",
        "[(String, String?)]() + (input.labels ?? []).map",
        "public var `default`: String",
        "public var `class`: String",
        "public var `repeat`: Int",
        "public var `init`: String?",
        "private enum CodingKeys: String, CodingKey",
        "case in_val = \"in\"",
        "case hub_mode = \"hub.mode\"",
        "case kind_val = \"type\"",
        "case `default`(KumiFailure)",
        "public func setToken_(",
        "public func fileUrl(",
    ] {
        assert!(swift.contains(holds), "Client.swift missing `{holds}`");
    }
    // Check Swift braces/parens/brackets are balanced.
    if let Err(e) = form::balanced(&swift) {
        panic!("generated Client.swift has unbalanced brackets/strings: {e}");
    }

    // --- Kotlin structural & balanced checks ---
    if let Err(e) = form::balanced(&kt) {
        panic!("generated Client.kt has unbalanced brackets/strings: {e}");
    }
    for holds in [
        "@Volatile var getToken: (() -> String?)? = null",
        "fun setToken(token: String?)",
        "private fun resolveToken(): String?",
        "private fun badSegment(raw: String): Boolean",
        "fun fileUrl(path: String): String",
        "if (value is Double && !value.isFinite()) throw IllegalArgumentException",
        "if (status in 200..299)",
        "if (status == 204 && text.isEmpty())",
        "if (code == 401 && getToken != null)",
        "filename*=utf-8''\", ignoreCase = true",
        "fun doubles(name: String): List<Double>",
        "fun bools(name: String): List<Boolean>",
        "fun raws(name: String): List<String>",
        "val `object`: String? = null,",
        "val `val`: Long? = null,",
        "val `when`: String? = null,",
        "val `fun`: Boolean? = null,",
        "Json.put(b, \"in\", in_val)",
        "Json.put(b, \"hub.mode\", hub_mode)",
        "Json.put(b, \"type\", kind_val)",
        "in_val = j.textOrNull(\"in\")",
        "hub_mode = j.textOrNull(\"hub.mode\")",
        "\"hub.mode\" to input.hub_mode",
        "fun setToken_(",
        "fun fileUrl_(",
        "{ input.toJson() }",
    ] {
        assert!(kt.contains(holds), "Client.kt missing `{holds}`");
    }

    // --- TypeScript structural checks ---
    for holds in [
        "export interface CallOptions",
        "\"hub.mode\"?: string;",
        "in?: string;",
        "due?: string | null;",
        "setToken_(input: SetTokenInput, options?: CallOptions)",
        "fileUrl_(input: FileUrlInput, options?: CallOptions)",
    ] {
        assert!(ts.contains(holds), "client.ts missing `{holds}`");
    }

    // --- TypeScript real `tsc --strict` + live execution against compiled Kumi server ---
    let ts_scenario = r#"import { KumiClient, kumiFile } from "./client";

declare const process: { argv: string[]; exit(code: number): never };

let steps = 0;
function check(what: string, ok: boolean, got?: unknown): void {
  if (!ok) {
    console.error("FAILED: " + what + (got === undefined ? "" : " · got " + JSON.stringify(got)));
    process.exit(1);
  }
  steps += 1;
  console.log("ok: " + what);
}

async function main(): Promise<void> {
  const baseUrl = process.argv[2] ?? "";
  const client = new KumiClient({ baseUrl: baseUrl + "///" });
  check("baseUrl strips multiple trailing slashes", client.baseUrl === baseUrl, client.baseUrl);

  // 1. fileUrl edge cases
  check("fileUrl resolves leading-slash path", client.fileUrl("/_kumi/files/a.png") === baseUrl + "/_kumi/files/a.png");
  check("fileUrl resolves relative path without leading slash", client.fileUrl("_kumi/files/a.png") === baseUrl + "/_kumi/files/a.png");
  check("fileUrl preserves query and fragment", client.fileUrl("/_kumi/files/a.png?dl=1&name=k%C3%B8b#top") === baseUrl + "/_kumi/files/a.png?dl=1&name=k%C3%B8b#top");
  check("fileUrl passes absolute https unchanged", client.fileUrl("https://cdn.example.com/a.png") === "https://cdn.example.com/a.png");
  check("fileUrl passes absolute HTTP unchanged", client.fileUrl("HTTP://cdn.example.com/a.png") === "HTTP://cdn.example.com/a.png");
  check("fileUrl returns empty for empty input", client.fileUrl("") === "");
  check("fileUrl rejects protocol-relative URL", client.fileUrl("//evil.example/x") === "");
  check("fileUrl rejects javascript scheme", client.fileUrl("javascript:alert(1)") === "");
  check("fileUrl rejects data scheme", client.fileUrl("data:text/html,hi") === "");
  check("fileUrl rejects dot-dot traversal", client.fileUrl("/_kumi/files/../../secret") === "");
  check("fileUrl rejects encoded dot-dot traversal", client.fileUrl("/_kumi/files/%2e%2e/secret") === "");
  check("fileUrl rejects encoded slash traversal", client.fileUrl("/_kumi/files/a%2fb") === "");
  const relClient = new KumiClient({ baseUrl: "" });
  check("fileUrl with empty baseUrl normalizes leading slash", relClient.fileUrl("_kumi/files/1") === "/_kumi/files/1" && relClient.fileUrl("/_kumi/files/1") === "/_kumi/files/1");

  // 2. Path-parameter traversal rejection (nothing sent on wire)
  let sentOnBad = 0;
  const spy = new KumiClient({
    baseUrl: "http://127.0.0.1:1",
    fetch: (async () => {
      sentOnBad += 1;
      return new Response("{}", { status: 200 });
    }) as unknown as typeof fetch,
  });
  for (const bad of ["", ".", "..", "/", "a/b", "../admin", "a\\b", "%2f", "%2F", "%5c", "%2e", "%2e%2e", "%2E%2E", ".%2e", "%2e.", "a\u0000b", "a\nb"]) {
    const r = await spy.itemsInspect({ slug: bad });
    check(`path traversal ${JSON.stringify(bad)} rejected locally`, !r.ok && r.error === "invalid" && r.status === 0, r);
  }
  check("zero requests sent for traversal inputs", sentOnBad === 0, sentOnBad);

  // 3. Special characters (#, ?, &, %, +, spaces, Danish UTF-8, emoji) in path + query + optional lists + json
  const specialSlug = "københavn 100% #1?a&b+c 🚀";
  const specialQ = "æøå ÆØÅ #hash?q=1&k=2+3%25 50% 🚀";
  const insp = await client.itemsInspect({
    slug: specialSlug,
    q: specialQ,
    tags: ["æøå", "a&b=c#d+e%f", "🚀"],
    nums: [1, 42, 99],
    meta: { city: "Århus", ratio: 0.75 },
    min_score: 12.5,
    flag: true,
    since: "2027-02-01",
    ext: "550e8400-e29b-41d4-a716-446655440000",
  });
  check(
    "special chars, Danish UTF-8, emoji, optional lists, json, float, bool, date, uuid round-trip over GET",
    insp.ok &&
      insp.value.slug === specialSlug &&
      insp.value.q === specialQ &&
      insp.value.has_tags &&
      JSON.stringify(insp.value.tags) === JSON.stringify(["æøå", "a&b=c#d+e%f", "🚀"]) &&
      insp.value.has_nums &&
      JSON.stringify(insp.value.nums) === JSON.stringify([1, 42, 99]) &&
      JSON.stringify(insp.value.meta) === JSON.stringify({ city: "Århus", ratio: 0.75 }) &&
      insp.value.min_score === 12.5 &&
      insp.value.flag === true &&
      insp.value.since === "2027-02-01" &&
      insp.value.ext === "550e8400-e29b-41d4-a716-446655440000",
    insp,
  );

  // Missing vs empty optional list on GET
  const inspOmitted = await client.itemsInspect({ slug: "a..b" });
  check("a..b allowed and omitted optional lists stay absent on GET", inspOmitted.ok && inspOmitted.value.slug === "a..b" && !inspOmitted.value.has_tags && !inspOmitted.value.has_nums, inspOmitted);
  const inspEmpty = await client.itemsInspect({ slug: "ops", tags: [], nums: [] });
  check("empty optional lists send zero query params on GET", inspEmpty.ok && !inspEmpty.value.has_tags && !inspEmpty.value.has_nums, inspEmpty);

  // 4. Int path parameter validation on GET (Number.isSafeInteger)
  const goodId = await client.itemsById({ id: 7, labels: ["alpha", "beta"] });
  check("valid int path param with list-only query works", goodId.ok && goodId.value.id === 7 && goodId.value.labels.length === 2, goodId);
  const fracPath = await client.itemsById({ id: 1.5 });
  check("fractional int path param rejected locally on GET", !fracPath.ok && fracPath.error === "invalid" && fracPath.status === 0 && (fracPath.detail ?? "").startsWith("id:"), fracPath);
  const hugePath = await client.itemsById({ id: 9007199254740993 });
  check("unsafe int path param (>2^53-1) rejected locally on GET", !hugePath.ok && hugePath.error === "invalid" && hugePath.status === 0, hugePath);
  const nanPath = await client.itemsById({ id: Number.NaN });
  check("NaN int path param rejected locally on GET", !nanPath.ok && nanPath.error === "invalid" && nanPath.status === 0, nanPath);

  // 5. POST 201 Created, reserved keywords, `param` wire renames, optional lists (undefined vs [] vs non-empty),
  //    nullable tri-state (omitted vs null vs value), nested keywords, file upload
  const file = await kumiFile(new TextEncoder().encode("hej verden æøå"), "rapport-æøå.txt", "text/plain");
  const created = await client.itemsCreate({
    default: "hello",
    class: "gold",
    delete: "soft",
    repeat: 3,
    init: "boot",
    object: "box",
    val: 9,
    when: "now",
    fun: true,
    in: "dk",
    "hub.mode": "subscribe",
    labels: ["a", "ø"],
    ids: [],
    due: null,
    at: "2027-03-01T10:00:00+02:00",
    uid: "550E8400-E29B-41D4-A716-446655440000",
    score: 98.25,
    extra: { nested: [1.5, "æøå"] },
    nested: { default: "nd", class: "nc", repeat: 4, object: "no", when: "nw", type: "custom" },
    doc: file,
  });
  check(
    "201 Created with keywords, param renames, empty vs present optional lists, nullable null, nested, and file",
    created.ok &&
      created.value.default === "hello" &&
      created.value.class === "gold" &&
      created.value.delete === "soft" &&
      created.value.repeat === 3 &&
      created.value.init === "boot" &&
      created.value.object === "box" &&
      created.value.val === 9 &&
      created.value.when === "now" &&
      created.value.fun === true &&
      created.value.in === "dk" &&
      created.value["hub.mode"] === "subscribe" &&
      created.value.labels_state === "present" &&
      created.value.ids_state === "empty" &&
      created.value.due_state === "null" &&
      created.value.due === null &&
      created.value.at === "2027-03-01T08:00:00.000Z" &&
      created.value.uid === "550e8400-e29b-41d4-a716-446655440000" &&
      created.value.score === 98.25 &&
      created.value.nested?.type === "custom" &&
      created.value.doc_name === "rapport-æøå.txt" &&
      created.value.doc_len === 17,
    created,
  );

  // Omitted optional lists and omitted nullable field vs concrete date value
  const createdOmitted = await client.itemsCreate({ default: "min", class: "c", repeat: 1, score: 0.5 });
  check(
    "omitted optional lists and omitted nullable field distinct from empty/null",
    createdOmitted.ok && createdOmitted.value.labels_state === "omitted" && createdOmitted.value.ids_state === "omitted" && createdOmitted.value.due_state === "omitted",
    createdOmitted,
  );
  const createdDated = await client.itemsCreate({ default: "dated", class: "c", repeat: 1, score: 2.5, due: "2027-05-15" });
  check("nullable field with value reports value", createdDated.ok && createdDated.value.due_state === "value" && createdDated.value.due === "2027-05-15", createdDated);

  // Declared error named `default`
  const conflict = await client.itemsCreate({ default: "conflict", class: "c", repeat: 1, score: 1 });
  check("declared error named `default` decodes cleanly", !conflict.ok && conflict.error === "default" && conflict.status === 409, conflict);

  // 6. 204 No Content
  const removed = await client.itemsRemove({ id: 1 });
  check("DELETE 204 No Content succeeds", removed.ok, removed);

  // 7. Method-name collision avoidance (`setToken_` and `fileUrl_` coexist with `setToken` and `fileUrl`)
  const tokEcho = await client.setToken_({ label: "no-collision" });
  check("script set/token disambiguated to setToken_", tokEcho.ok && tokEcho.value.label === "no-collision", tokEcho);
  const urlEcho = await client.fileUrl_({ "hub.mode": "verify" });
  check("script file/url disambiguated to fileUrl_ with param hub.mode", urlEcho.ok && urlEcho.value.mode === "verify", urlEcho);

  console.log(`edge-cases client: all ${steps} steps passed`);
}

main().catch((e) => {
  console.error("FAILED: " + String(e));
  process.exit(1);
});
"#;

    std::fs::write(ts_out.join("scenario.ts"), ts_scenario).unwrap();
    typecheck_ts(&ts_out);

    let db = tmp("client-hardening-edge.db");
    let server = Server::start(&build_plain(&dir), db.to_str().unwrap(), "client-hardening-edge", &[]).unwrap();
    let url = format!("http://{}", server.addr);

    // Run under Bun
    if has("bun", "--version") {
        let (ok, said) = run(&ts_out, "bun", &["scenario.ts", &url]).unwrap();
        println!("{said}");
        assert!(ok && said.contains("edge-cases client: all ") && said.contains(" steps passed") && !said.contains("FAILED"), "{said}");
    }
    // Also verify Node (modern Node runs TypeScript natively via type stripping when file extension or flag allows; check version)
    if has("node", "--version") {
        let (ok, said) = run(&ts_out, "node", &["scenario.ts", &url]).unwrap();
        if !ok && said.contains("ERR_MODULE_NOT_FOUND") {
            // Node ESM requires explicit `.ts` extension on relative imports; rewrite import for Node run.
            let node_src = ts_scenario.replace(r#"from "./client""#, r#"from "./client.ts""#);
            std::fs::write(ts_out.join("scenario.node.ts"), node_src).unwrap();
            let (ok2, said2) = run(&ts_out, "node", &["scenario.node.ts", &url]).unwrap();
            println!("{said2}");
            assert!(
                ok2 && said2.contains("edge-cases client: all ") && said2.contains(" steps passed") && !said2.contains("FAILED"),
                "Node run failed:\n{said2}"
            );
        } else {
            println!("{said}");
            assert!(ok && said.contains("edge-cases client: all ") && said.contains(" steps passed") && !said.contains("FAILED"), "Node run failed:\n{said}");
        }
    }

    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&ts_out);
    let _ = std::fs::remove_dir_all(&swift_out);
    let _ = std::fs::remove_dir_all(&kt_out);
    let _ = std::fs::remove_file(&db);
}

#[test]
fn typescript_auth_abort_non_json_errors_and_live_ws_sse_hardening() {
    let dir = tmp("client-hardening-proto-app");
    build_edge_app(&dir);
    let ts_out = tmp("client-hardening-proto-ts");
    std::fs::create_dir_all(&ts_out).unwrap();
    generate(&dir, "ts", &ts_out);

    let ts_scenario = r#"import { KumiClient } from "./client";

declare const process: { exit(code: number): never };

let steps = 0;
function check(what: string, ok: boolean, got?: unknown): void {
  if (!ok) {
    console.error("FAILED: " + what + (got === undefined ? "" : " · got " + JSON.stringify(got)));
    process.exit(1);
  }
  steps += 1;
  console.log("ok: " + what);
}

function sleep(ms: number): Promise<void> {
  return new Promise((done) => setTimeout(done, ms));
}

async function main(): Promise<void> {
  // 1. Non-JSON 502 / 503 / 413 / 429 & empty 500 & malformed 200 responses (never throws JSON.parse crash!)
  const errorCases: { label: string; status: number; body: string; wantCode: string; wantMsgSub: string }[] = [
    { label: "502 HTML gateway error", status: 502, body: "<html><body><h1>502 Bad Gateway</h1></body></html>", wantCode: "http-502", wantMsgSub: "502 Bad Gateway" },
    { label: "503 plain text unavailable", status: 503, body: "Service Unavailable", wantCode: "http-503", wantMsgSub: "Service Unavailable" },
    { label: "413 HTML payload too large", status: 413, body: "<html>413 Request Entity Too Large</html>", wantCode: "http-413", wantMsgSub: "413 Request Entity Too Large" },
    { label: "429 plain text rate limit", status: 429, body: "Too Many Requests", wantCode: "http-429", wantMsgSub: "Too Many Requests" },
    { label: "500 empty body", status: 500, body: "", wantCode: "http-500", wantMsgSub: "" },
    { label: "200 HTML captive portal", status: 200, body: "<html>login</html>", wantCode: "decode-error", wantMsgSub: "<html>login</html>" },
    { label: "200 JSON array instead of object", status: 200, body: "[1,2,3]", wantCode: "decode-error", wantMsgSub: "[1,2,3]" },
    { label: "200 JSON null", status: 200, body: "null", wantCode: "decode-error", wantMsgSub: "null" },
  ];
  for (const tc of errorCases) {
    const c = new KumiClient({
      baseUrl: "http://mock.test",
      fetch: (async () => new Response(tc.body, { status: tc.status })) as unknown as typeof fetch,
    });
    const r = await c.itemsById({ id: 1 });
    check(
      `handles ${tc.label} cleanly`,
      !r.ok && r.error === "unexpected" && r.code === tc.wantCode && r.status === tc.status && r.message.includes(tc.wantMsgSub),
      r,
    );
  }

  // 2. AbortSignal cancellation: pre-aborted AND mid-flight abort
  {
    let calls = 0;
    const c = new KumiClient({
      baseUrl: "http://mock.test",
      fetch: (async (_url: unknown, init?: RequestInit) => {
        calls += 1;
        return new Promise<Response>((_resolve, reject) => {
          init?.signal?.addEventListener("abort", () => reject(new Error("aborted!")), { once: true });
        });
      }) as unknown as typeof fetch,
    });
    const pre = new AbortController();
    pre.abort();
    const rPre = await c.itemsById({ id: 1 }, { signal: pre.signal });
    check("pre-aborted AbortSignal skips fetch and returns request-aborted", !rPre.ok && rPre.code === "request-aborted" && rPre.status === 0 && calls === 0, { rPre, calls });

    const mid = new AbortController();
    const pMid = c.itemsById({ id: 1 }, { signal: mid.signal });
    await sleep(10);
    mid.abort();
    const rMid = await pMid;
    check("mid-flight AbortSignal cancels cleanly without throwing", !rMid.ok && rMid.code === "request-aborted" && rMid.status === 0 && calls === 1, { rMid, calls });
  }

  // 3. Bearer token vs session cookie, token rotation, 401 single-retry, and throwing getToken on 401
  {
    const seenAuth: (string | null)[] = [];
    const seenCookie: (string | null)[] = [];
    let tok = "jwt-v1";
    let failFirst = true;
    const c = new KumiClient({
      baseUrl: "http://mock.test",
      session: "sess-1",
      getToken: () => tok,
      fetch: (async (_url: unknown, init?: RequestInit) => {
        const hdrs = (init?.headers ?? {}) as Record<string, string>;
        seenAuth.push(hdrs["authorization"] ?? null);
        seenCookie.push(hdrs["cookie"] ?? null);
        if (failFirst && hdrs["authorization"] === "Bearer jwt-v1") {
          failFirst = false;
          tok = "jwt-v2";
          return new Response(JSON.stringify({ error: "unauthorized", message: "expired" }), { status: 401 });
        }
        return new Response(JSON.stringify({ id: 1, labels: [] }), { status: 200 });
      }) as unknown as typeof fetch,
    });
    const res = await c.itemsById({ id: 1 });
    check(
      "401 refreshes token once and retries with new bearer token alongside session cookie",
      res.ok &&
        seenAuth.length === 2 &&
        seenAuth[0] === "Bearer jwt-v1" &&
        seenAuth[1] === "Bearer jwt-v2" &&
        seenCookie[0] === "__Host-kumi_session=sess-1; kumi_session=sess-1",
      { res, seenAuth, seenCookie },
    );

    // If getToken throws during 401 retry, original 401 is preserved (not turned into network-error).
    let attemptNum = 0;
    const cThrow = new KumiClient({
      baseUrl: "http://mock.test",
      getToken: () => {
        attemptNum += 1;
        if (attemptNum === 1) return "jwt-old";
        throw new Error("idp unreachable");
      },
      fetch: (async () => new Response(JSON.stringify({ error: "unauthorized", message: "token expired" }), { status: 401 })) as unknown as typeof fetch,
    });
    const r401 = await cThrow.itemsById({ id: 1 });
    check("throwing getToken on 401 retry preserves original 401 error", !r401.ok && r401.error === "unauthorized" && r401.status === 401, r401);

    // setToken normalizes empty string to null
    const cNorm = new KumiClient({ baseUrl: "http://mock.test", apiKey: "" });
    check("empty apiKey normalized to null", cNorm.apiKey === null, cNorm.apiKey);
    cNorm.setToken("tok-a");
    check("setToken sets bearer token", cNorm.apiKey === "tok-a");
    cNorm.setToken("");
    check("setToken('') normalizes to null", cNorm.apiKey === null, cNorm.apiKey);
  }

  // 4. WebSocket live subscription hardening:
  //    - malformed JSON frames ("{broken", "null", "123", missing id) ignored safely
  //    - concurrent 401 across 2 subs coalesced into 1 refresh; unsubscribed sub ignored on refresh fail
  //    - wsEverOpened prevents permanent SSE fallback when a reconnect fails before onopen
  //    - auth close code 4401 (no getToken) / 4403 notifies subs and pauses reconnect; setToken resumes
  //    - close() clears wsSubs & reconnect timer cleanly
  {
    const OrigWS = globalThis.WebSocket;
    const sockets: FakeWS[] = [];
    class FakeWS {
      static readonly OPEN = 1;
      readyState = 0;
      sent: string[] = [];
      onopen: (() => void) | null = null;
      onmessage: ((ev: { data: string }) => void) | null = null;
      onclose: ((ev?: { code?: number; reason?: string }) => void) | null = null;
      onerror: (() => void) | null = null;
      constructor(_url: string) {
        sockets.push(this);
      }
      send(data: string): void {
        this.sent.push(data);
      }
      close(): void {
        this.readyState = 3;
      }
    }
    (globalThis as unknown as { WebSocket: typeof FakeWS }).WebSocket = FakeWS;
    try {
      let sseFallbacks = 0;
      let tokenVer = 1;
      let refreshCalls = 0;
      const wsClient = new KumiClient({
        baseUrl: "http://ws.test",
        getToken: async () => {
          refreshCalls += 1;
          return "jwt-" + String(tokenVer);
        },
        fetch: (async () => {
          sseFallbacks += 1;
          return new Response("{}", { status: 200 });
        }) as unknown as typeof fetch,
      });

      const events1: unknown[] = [];
      const events2: unknown[] = [];
      const u1 = wsClient.watchItemsInspect({ slug: "s1" }, (r) => events1.push(r));
      const u2 = wsClient.watchItemsInspect({ slug: "s2" }, (r) => events2.push(r));
      const sock1 = sockets[0]!;
      sock1.readyState = FakeWS.OPEN;
      sock1.onopen?.();
      await sleep(20);
      const subs = sock1.sent.map((s) => JSON.parse(s) as { op?: string; id?: string }).filter((m) => m.op === "sub");
      check("WS sent auth and both sub frames on open", subs.length === 2 && sock1.sent[0] === JSON.stringify({ op: "auth", token: "jwt-1" }), sock1.sent);
      const id1 = subs[0]!.id!;
      const id2 = subs[1]!.id!;

      // Malformed / non-object frames must not crash or trigger events
      sock1.onmessage?.({ data: "{not valid json" });
      sock1.onmessage?.({ data: "null" });
      sock1.onmessage?.({ data: "123" });
      sock1.onmessage?.({ data: JSON.stringify({ op: "data" }) });
      check("malformed and null WS frames safely ignored", events1.length === 0 && events2.length === 0, { events1, events2 });

      // Concurrent 401 frames on BOTH subs trigger a SINGLE getToken refresh and flash ZERO errors
      const beforeRefresh = refreshCalls;
      tokenVer = 2;
      sock1.onmessage?.({ data: JSON.stringify({ op: "err", id: id1, status: 401, body: { error: "unauthorized", message: "exp" } }) });
      sock1.onmessage?.({ data: JSON.stringify({ op: "err", id: id2, status: 401, body: { error: "unauthorized", message: "exp" } }) });
      await sleep(20);
      const authFrames = sock1.sent.map((s) => JSON.parse(s) as { op?: string; token?: string }).filter((m) => m.op === "auth");
      check(
        "concurrent WS 401s coalesce into one token refresh with zero spurious error flashes",
        refreshCalls === beforeRefresh + 1 &&
          authFrames.length === 2 &&
          authFrames[1]?.token === "jwt-2" &&
          events1.length === 0 &&
          events2.length === 0,
        { refreshCalls, beforeRefresh, authFrames, events1, events2 },
      );

      // Failed reconnect after wsEverOpened MUST NOT permanently fall back to SSE
      sock1.onclose?.({ code: 1006, reason: "restart" });
      await sleep(1150);
      check("WS scheduled reconnect after 1006 drop", sockets.length === 2 && sseFallbacks === 0, { len: sockets.length, sseFallbacks });
      // Fail socket 2 BEFORE onopen: must stay on WS (not fall back to SSE!)
      sockets[1]!.onclose?.({ code: 1006, reason: "still restarting" });
      check("failed WS reconnect after prior open does not permanently fall back to SSE", sseFallbacks === 0, sseFallbacks);

      // close() during pending reconnect timer cancels timer cleanly (no zombie socket)
      wsClient.close();
      u1();
      u2();
      const countAfterClose = sockets.length;
      await sleep(2200);
      check("client.close() cancels pending WS reconnect timer cleanly", sockets.length === countAfterClose, { countAfterClose, now: sockets.length });

      // Auth close code 4401 without getToken reports unauthorized and pauses reconnect until setToken
      const staticWs = new KumiClient({
        baseUrl: "http://ws.test",
        apiKey: "bad-key",
        fetch: (async () => new Response("{}", { status: 200 })) as unknown as typeof fetch,
      });
      const authEvents: { ok: boolean; error?: string; status?: number }[] = [];
      const uAuth = staticWs.watchItemsInspect({ slug: "auth" }, (r) => authEvents.push(r.ok ? { ok: true } : { ok: false, error: r.error, status: r.status }));
      const authSock1 = sockets[sockets.length - 1]!;
      authSock1.readyState = FakeWS.OPEN;
      authSock1.onopen?.();
      await sleep(20);
      const socksBeforeAuthClose = sockets.length;
      authSock1.onclose?.({ code: 4401, reason: "invalid api key" });
      check(
        "WS close code 4401 without getToken delivers unauthorized error",
        authEvents.length === 1 && !authEvents[0]!.ok && authEvents[0]!.error === "unauthorized" && authEvents[0]!.status === 401,
        authEvents,
      );
      await sleep(1150);
      check("WS close code 4401 without getToken does not spin-reconnect", sockets.length === socksBeforeAuthClose, { before: socksBeforeAuthClose, now: sockets.length });
      staticWs.setToken("good-key");
      check("setToken resumes paused WS subscription", sockets.length === socksBeforeAuthClose + 1, { before: socksBeforeAuthClose, now: sockets.length });
      uAuth();
    } finally {
      globalThis.WebSocket = OrigWS;
    }
  }

  // 5. SSE live subscription hardening: reader cancellation + ignoring stale buffered patches after unsubscribe + liveQuery.close()
  {
    let readerCancelled = false;
    let dataFetches = 0;
    const sseClient = new KumiClient({
      baseUrl: "http://sse.test",
      websocket: false,
      fetch: (async (_url: unknown, init?: RequestInit) => {
        const hdrs = (init?.headers ?? {}) as Record<string, string>;
        if ((hdrs["accept"] ?? "").includes("text/event-stream")) {
          const enc = new TextEncoder();
          const stream = new ReadableStream<Uint8Array>({
            start(controller) {
              // Emit two patches in a single chunk; subscriber unsubscribes on the first delivery.
              controller.enqueue(enc.encode(": open\n\nevent: patch\ndata: 1\n\nevent: patch\ndata: 2\n\n"));
            },
            cancel() {
              readerCancelled = true;
            },
          });
          return new Response(stream, { status: 200, headers: { "content-type": "text/event-stream" } });
        }
        dataFetches += 1;
        return new Response(
          JSON.stringify({
            slug: "s",
            q: null,
            has_tags: false,
            tags: [],
            has_nums: false,
            nums: [],
            meta: null,
            min_score: null,
            flag: null,
            since: null,
            ext: null,
            seq: dataFetches,
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      }) as unknown as typeof fetch,
    });
    const delivered: unknown[] = [];
    let stop: (() => void) | null = null;
    stop = sseClient.watchItemsInspect({ slug: "s" }, (r) => {
      delivered.push(r);
      stop?.();
    });
    await sleep(60);
    check(
      "SSE unsubscribe on initial delivery cancels stream body and ignores buffered patches",
      delivered.length === 1 && readerCancelled && dataFetches === 1,
      { delivered: delivered.length, readerCancelled, dataFetches },
    );

    // Mid-stream unsubscribe on patch 1 cancels active reader and ignores buffered patch 2 in same chunk
    readerCancelled = false;
    dataFetches = 0;
    const delivered2: unknown[] = [];
    let stop2: (() => void) | null = null;
    stop2 = sseClient.watchItemsInspect({ slug: "s" }, (r) => {
      delivered2.push(r);
      if (delivered2.length === 2) stop2?.();
    });
    await sleep(60);
    check(
      "SSE mid-stream unsubscribe cancels active reader and ignores stale buffered patch 2",
      delivered2.length === 2 && readerCancelled && dataFetches === 2,
      { delivered2: delivered2.length, readerCancelled, dataFetches },
    );

    // liveQuery.close() ignores late updates
    const lq = sseClient.queryItemsInspect({ slug: "s" });
    let lqNotified = 0;
    lq.subscribe(() => {
      lqNotified += 1;
    });
    lq.close();
    await sleep(60);
    check("liveQuery.close() prevents late notifications", lqNotified === 0 && lq.getSnapshot().status === "loading", { lqNotified, snap: lq.getSnapshot() });
  }

  console.log(`proto-hardening client: all ${steps} steps passed`);
}

main().catch((e) => {
  console.error("FAILED: " + String(e));
  process.exit(1);
});
"#;

    std::fs::write(ts_out.join("scenario.ts"), ts_scenario).unwrap();
    typecheck_ts(&ts_out);

    if has("bun", "--version") {
        let (ok, said) = run(&ts_out, "bun", &["scenario.ts"]).unwrap();
        println!("{said}");
        assert!(ok && said.contains("proto-hardening client: all ") && said.contains(" steps passed") && !said.contains("FAILED"), "{said}");
    }
    if has("node", "--version") {
        let node_src = ts_scenario.replace(r#"from "./client""#, r#"from "./client.ts""#);
        std::fs::write(ts_out.join("scenario.node.ts"), node_src).unwrap();
        let (ok, said) = run(&ts_out, "node", &["scenario.node.ts"]).unwrap();
        println!("{said}");
        assert!(ok && said.contains("proto-hardening client: all ") && said.contains(" steps passed") && !said.contains("FAILED"), "Node run failed:\n{said}");
    }

    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&ts_out);
}
