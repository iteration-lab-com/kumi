# Typed clients

```
kumi client ts        # clients/ts/client.ts
kumi client swift     # clients/swift/Client.swift
kumi client kotlin    # clients/kotlin/Client.kt
kumi client swift --out ../ios/Sources/App
```

One file per language, generated from the specs: a function for every script that has a route, with the script's input, output and errors as types of that language. The client keeps the session, and every live page has a function that keeps its output up to date.

The file has no dependency beyond the platform's own library, and the same specs always give the same bytes. Commit it, and run the command again when a spec changes: the diff is what changed for callers, and the compiler of the calling code then says where.

| | Needs | Made of |
|---|---|---|
| TypeScript | a `fetch` whose responses can be read as a stream (browsers, Bun, Node 18 or newer, Deno; the tests run it on Bun) | `fetch`, a stream reader |
| Swift | a Swift 6 compiler (Xcode 16 or newer); iOS 15, macOS 12 or newer | `URLSession`, `Codable` |
| Kotlin | Kotlin 1.9 or newer; Android, or any JVM | `HttpURLConnection`, a JSON reader inside the file |

**What has been proven.** The test suite generates each client and runs one scenario against the served example app: a typed error while signed out, `rate_limited` as a named error, sign in, a page as data, a live update after an action and a second one that arrives as a patch, declared errors as their own values, sign out (`crates/kumi/tests/clients.rs`). The Kotlin scenario also sends a file and an invoice with its lines to the example, and stays silent for a push that left its page the same. TypeScript is type-checked with `tsc` and run with Bun; Swift is compiled with `swiftc`, in the Swift 5 and Swift 6 language modes, and run. Kotlin is compiled with `kotlinc`, with warnings as errors, and run on a JVM: with Kotlin 2.1.21 and with Kotlin 1.9.25, both on Java 17. A language whose tools are not installed is skipped by the tests, which say so; for Kotlin, `KUMI_KOTLINC=<path of a kotlinc>` names a compiler that is not on the `PATH`, and without one only the file's form is checked. `KUMI_KOTLINC_OLDEST=<path of a kotlinc 1.9>` names a second compiler that must take the client and the scenario without a warning too: Kotlin 1.9 warns where 2.x does not (a parameter that is not used), and that is how the one fault in the generated client was found.

The parts that came later each have a step per language, against a served app: lists, dates and numbers beyond 2^53 (`clients_wide.rs`), a file in a call (`uploads.rs`), nested values (`nested_values.rs`); a path parameter of dots is tried on a server that writes down what reaches it (`review2_clients.rs`). The live protocol is played line by line to the Swift client (`clients_live_swift.rs`) and to the Kotlin client (`clients_kotlin.rs`): `: open`, a ping, a patch, a whole page, and a push after which the page is what it was. `clients_kotlin.rs` also writes down what the Kotlin client sends (the session under both names of its cookie, an API key as `Authorization: Bearer`) and runs it against the example served as in production with the `api-keys` component: sign in, a key made, used, refused when wrong, and refused once revoked. The TypeScript and Swift clients' cookie names are held as text (`hardening2.rs`), and their API key is not run by a test.

What no language's test covers: a stream that the server ends or refuses. On Android the Kotlin client is compiled into the app `kumi mobile android` writes ([mobile.md](mobile.md)) and was run there in an emulator, over plain `http`: a native screen's subscription, with the session the web view handed over. It has not been run against an `https` server from Android.

## What one script becomes

`scripts/invoices/add_line/spec.toml` says `route = "POST /invoices/:id/lines"`, four input fields, three output fields and three errors. In TypeScript:

```ts
export interface InvoicesAddLineInput {
  id: number;
  description: string;
  quantity: number;
  unit_price: number;
}
export interface InvoicesAddLineOutput {
  id: number;
  line_id: number;
  total: number;
}
export const InvoicesAddLineErrors = ["not_found", "not_a_draft", "total_too_large", "invalid", "unauthorized", "forbidden", "bad_request", "unexpected"] as const;
export type InvoicesAddLineError = (typeof InvoicesAddLineErrors)[number];

// in class KumiClient
invoicesAddLine(input: InvoicesAddLineInput): Promise<Result<InvoicesAddLineOutput, InvoicesAddLineError>>
```

In Swift the same script is `func invoicesAddLine(_ input: InvoicesAddLineInput) async throws(InvoicesAddLineError) -> InvoicesAddLineOutput`, with `InvoicesAddLineError` an enum (`.notFound`, `.notADraft`, `.totalTooLarge`, ...). In Kotlin it is `fun invoicesAddLine(input: InvoicesAddLineInput): KumiResult<InvoicesAddLineOutput, InvoicesAddLineError>`, with `InvoicesAddLineError` an enum class (`NOT_FOUND`, `NOT_A_DRAFT`, ...).

- **Names.** The function is the shard and the script joined (`invoices/add_line` is `invoicesAddLine`); its types start with the same words (`InvoicesAddLineInput`). A row of a page's output is named after its query: `InvoicesShowLinesRow`. Two scripts whose names join to the same word are refused, with both named.
- **Fields keep the names of the spec**, underscores included (`unit_price`), in every language: one name from the SQL to the screen, and nothing to map.
- **Types.** `int` is `number`, `Int`, `Long`. `text` is `string`, `String`, `String`. `bool` is `boolean`, `Bool`, `Boolean`. An optional input field may be left out; an optional output field or a `row?:` is `null` or `nil` when absent; `rows:` is an array or list.
- **Lists.** `list:int` and `list:text` are `number[]` and `string[]`, `[Int]` and `[String]`, `List<Long>` and `List<String>`, as input and as output. A list in a page's input travels in the query string as one pair per item (`ids=1&ids=2`); in an action's input it is a JSON array. In Kotlin an input list may be left out (it is empty by default); in TypeScript and Swift it is always given.
- **Dates and times** travel as their text and are typed as text: `2026-12-31` for a `date`, `2026-12-31T09:30:00.000Z` for a `datetime` (the server also takes a time with an offset and returns it in UTC). The clients do not parse them: hand them to the platform's own date type where you need arithmetic.
- **`int` is 64 bits, and a JavaScript `number` is exact only up to 2^53 - 1.** Swift's `Int` and Kotlin's `Long` hold every value. The TypeScript client checks instead of rounding: a call whose input holds a number that is not a whole number within ±(2^53 - 1) is not sent and comes back as `invalid` (`status` 0, `detail` naming the field), and an answer that holds a larger number comes back as the catch-all error with `code` `"decode-error"` and the path of the value (`things[0].big`), never as a rounded value. Ids, amounts in cents and times in milliseconds are far below the limit; a field that can really exceed it should be `text` in the spec.
- **A script without input** takes no argument: `client.invoicesList()`.
- **Jobs have no function.** They have no route.

## Calling

```ts
import { KumiClient } from "./client";

const client = new KumiClient({ baseUrl: "https://app.example.com" });

const added = await client.invoicesAddLine({ id: 1, description: "Hosting", quantity: 2, unit_price: 500 });
if (added.ok) {
  console.log(added.value.total);
} else {
  switch (added.error) {            // every case is known to the compiler
    case "not_a_draft": ...
    case "invalid": console.log(added.detail);   // "quantity: must be at least 1"
    ...
  }
}
```

```swift
let client = KumiClient(baseURL: "https://app.example.com")

do {
    let added = try await client.invoicesAddLine(InvoicesAddLineInput(id: 1, description: "Hosting", quantity: 2, unit_price: 500))
    print(added.total)
} catch {
    switch error {                   // InvoicesAddLineError, not `any Error`
    case .notADraft: ...
    case .invalid(let failure): print(failure.detail ?? "")
    ...
    }
}
```

```kotlin
val client = KumiClient("https://app.example.com")

when (val added = client.invoicesAddLine(InvoicesAddLineInput(id = 1, description = "Hosting", quantity = 2, unit_price = 500))) {
    is KumiResult.Ok -> println(added.value.total)
    is KumiResult.Failed -> when (added.error) {
        InvoicesAddLineError.NOT_A_DRAFT -> ...
        InvoicesAddLineError.INVALID -> println(added.failure.detail)
        ...
    }
}
```

A call never throws for something the server said, and in TypeScript and Kotlin it never throws at all. The Kotlin functions block until the server has answered: call them from a background thread (on Android never from the main thread).

How a call travels: path parameters go into the path, percent-encoded. A page is a `GET` with its other input in the query string and `Accept: application/json`, which is what makes the server answer with the page's output instead of its HTML. An action sends its input as a JSON object.

## Nested values

A script's declared types (`[types.Line]`) are types of the client, named after the script: `OrdersPlaceLine` in all three (two scripts may each declare a `Line`). An input or output field of that type is `OrdersPlaceLine`, an optional one `OrdersPlaceLine | null` (and `?:` as input), `OrdersPlaceLine?`, `OrdersPlaceLine?`; a list is `OrdersPlaceLine[]`, `[OrdersPlaceLine]`, `List<OrdersPlaceLine>`. They travel as JSON objects. A broken rule inside one is the error `invalid` with the place in `detail` (`lines[1].quantity: must be at least 1`). All three clients are compiled and run against a served app in kumi's own tests (`crates/kumi/tests/nested_values.rs`: TypeScript with `tsc` and Bun, Swift with `swiftc`, Kotlin with `kotlinc` on a JVM, each where its tools are installed).

## Files

A script that takes a file (`type = "file"`) has it in its input as an `KumiFile` in every client: the file's name, the content type as far as the sender knows it, and the bytes as base64. It travels inside the JSON body of the call, like every other field.

```ts
import { KumiClient, kumiFile } from "./client";
const r = await client.invoicesAttach({ id: 7, doc: await kumiFile(fileInput.files[0]) });   // a File, a Blob or bytes
```

```swift
let doc = KumiFile(name: "receipt.pdf", type: "application/pdf", data: pdfData)
let out = try await client.invoicesAttach(InvoicesAttachInput(id: 7, doc: doc))
```

```kotlin
val out = client.invoicesAttach(InvoicesAttachInput(id = 7, doc = KumiFile("receipt.pdf", "application/pdf", bytes)))
```

- **For small files.** The body of a call is bound by the server's `KUMI_MAX_BODY` (a megabyte unless it was raised), and base64 makes a file a third larger: about 700 kB of file fits the default. A larger file is posted as a form (`multipart/form-data`) to the same address, which the server reads as it arrives; the clients have no function for that, a `fetch` with a `FormData` or a `URLSession` upload does it.
- A file that is larger than its field's `max_bytes`, or of a type the field does not take, is the error `invalid` with the field named in `detail`, as for any other input.
- **A script that answers a file** (`[output] file`) is a call like any other, and what it returns is the file: `{ name, type, bytes }` (TypeScript, `bytes` a `Uint8Array`), `KumiFileAnswer` with `name`, `type` and `data` (Swift) or `bytes` (Kotlin). The name is the one in the answer's `Content-Disposition`, the type its `Content-Type` without parameters. Errors are the script's as always. The whole file is held in memory by the client: for a large kept file give the user its address on a page instead. All three clients are compiled and run against the example's CSV download in the suite (`clients.rs`), each where its tools are installed.
- A kept file's address is not in an output: a page prints it (`{{ id | file_url }}`). A native screen that needs one gets it from a page or shows the page.
- **What has been proven**: `crates/kumi/tests/uploads.rs` generates the three clients for an app that takes files. The TypeScript one is type-checked with `tsc` and run with Bun (bytes, a `Blob`, a file over its limit, a type that lies); the Swift one is compiled with `swiftc` and run (bytes, a file over its limit). The Kotlin one is compiled with `kotlinc`, warnings as errors, and run on a JVM (bytes, a name with quotes in it, a file over its limit, a type that lies). Each is skipped, and says so, where its tools are missing.

## Errors

Every script's error type holds, in this order:

1. the errors its spec declares;
2. the four the framework can answer for any script: `invalid` (the input broke a rule; the field and the reason are in `detail`), `unauthorized` (nobody is signed in, or the script turned a signed-out caller away), `forbidden` (signed in, wrong role, or the script turned this caller away), `bad_request` (the request could not be read);
3. for a script whose spec has a `limit`: `rate_limited` (status `429`: the caller made more calls than the limit allows in the window, and the script did not run);
4. `unexpected`: everything else. The server could not be reached, answered `500`, `503` or `504` (or `429` for something other than a script's own limit, such as too many live pages), or named an error this build of the client does not know (the spec gained one since it was generated). A script that itself declares an error called `unexpected` gets `unexpected_` for this one.

With the error comes what the server sent: its `code`, the HTTP `status`, the `message` (the sentence the spec gives the error, for showing to a person) and for `invalid` the `detail`. When the client makes the code up itself it holds a hyphen, which no declared error can: `network-error` (status 0), `decode-error` (an answer that does not fit the types) and `http-<status>` (an answer that names no error).

## The session

Signing in sets a signed cookie, good for 30 days: `__Host-kumi_session` from a server in production, `kumi_session` from one in development mode. The client holds its value itself and sends it with every call under both names, so a session is one string that an app can store and hand on:

```ts
const client = new KumiClient({
  baseUrl,
  session: saved,                      // what onSession handed out last time, or null
  onSession: (value) => save(value),   // called on sign-in (the value) and on sign-out (null)
});
```

Swift: `KumiClient(baseURL:session:onSession:)`. Kotlin: `KumiClient(baseUrl, session, onSession)`. In all three `client.session` can be read and set at any time.

- **A native app** keeps the value where the platform keeps secrets (the Keychain on iOS, storage backed by the Keystore on Android) and passes it to the client at start. An app made with `kumi mobile` does not need to: there the web view's cookie store keeps the session and the shell hands it to the client ([mobile.md](mobile.md)).
- **In a browser**, on a page of the app itself, the browser holds the cookie and sends it; the cookie is `HttpOnly`, so the client never sees it and `session` stays `null`. Use `baseUrl: ""`. The server sends no CORS headers, so a page of another origin cannot call it from a browser.
- The value is the cookie as the server signed it. It carries the caller's id and role as they were at sign-in ([AGENTS.md](../AGENTS.md), "A role is as old as the session").

## An API key in place of a session

A program that is no person signs in with a key. In an app that takes keys (`[api_keys]` in its `kumi.toml`; the `api-keys` component makes and revokes them), give the client the key and every call carries it as `Authorization: Bearer <key>`:

```ts
const client = new KumiClient({ baseUrl, apiKey: process.env.APP_KEY });
```

Swift: `KumiClient(baseURL:apiKey:)`. Kotlin: `KumiClient(baseUrl, apiKey = key)`. The server decides a request that names a key by the key alone; a key that is wrong or revoked is `unauthorized`. Keep a key out of anything a browser loads: it does not expire with a tab.

## Live pages

A page that declares `watch` or `live` gets a second function:

```ts
const stop = client.watchInvoicesShow({ id: 1 }, (result) => {
  if (result.ok) render(result.value);
});
// later
stop();
```

In TypeScript, every page also gets a deduplicated, ref-counted `LiveQuery` handle (`client.queryInvoicesShow({ id: 1 })`) compatible with React's `useSyncExternalStore` (zero npm dependencies — bind once with `createUseKumiQuery`):

```ts
import * as React from "react";
import { KumiClient, createUseKumiQuery } from "./client";

const client = new KumiClient({ baseUrl: "" });
export const useKumiQuery = createUseKumiQuery(React);

// Inside any React component (live pages stream updates automatically; multiple
// components on the same key share one SSE stream and close it on unmount):
const state = useKumiQuery(client.queryInvoicesShow({ id: 1 }));
```

```swift
for await result in client.watchInvoicesShow(InvoicesShowInput(id: 1)) {
    if case .success(let page) = result { render(page) }
}
```

```kotlin
val watching = client.watchInvoicesShow(InvoicesShowInput(id = 1)) { result -> ... }   // called on a thread of its own
watching.close()
```

It delivers the page's output as it is now, and again after every change, each time as the result of an ordinary call with the same types. Underneath it follows [the live-page protocol](how-it-works.md#the-live-page-protocol):

- It opens the page's stream and then fetches the page as JSON: the stream is subscribed before the server answers, so no change can fall between the two. A push is taken as "this changed" and answered with another fetch. The server sends a push only when the rendered page changed (a write to what the page watches that leaves the page as it is sends nothing), so a push is worth its fetch. A page that does not change keeps its stream open with a comment line every 20 seconds, which no client counts as a push.
- A result that is equal to the one before is not delivered again.
- A stream the server ends (it ends every stream after about ten minutes) is opened again after a second, and the page is fetched again to catch up. A stream that is refused because the server is full, or a server that cannot be reached, is tried again with a pause that doubles up to a minute.
- When the page refuses the caller (`unauthorized` after a sign-out, a declared `not_found` after the row is gone), that error is delivered once and the subscription ends.
- Stopping: call the function that `watch...` returned (TypeScript), end the loop or cancel its task (Swift), `close()` (Kotlin; from any thread, Android's main thread included).

Each subscription is one open stream, and a server lets one caller hold 64 of them (`KUMI_MAX_LIVE_PER_CALLER`).

**Swift.** `URLSession` reports a response only when its first body byte arrives. Every stream now begins with a comment line (`: open`), so that byte comes at once. The Swift client fetches the page as soon as it has asked for the stream, and once more at the stream's first sign of life, which is that line: a change that commits in the few milliseconds between the first fetch and the server subscribing the stream is picked up by the second fetch. A push is `event: patch` or, where the server has no earlier render to patch against, `event: html`; the client treats both as "changed" and fetches. Compiled and run: the scenario in `crates/kumi/tests/clients/` changes the page right after its first delivery, with no pause, and `crates/kumi/tests/clients_live_swift.rs` plays a stream line by line (`: open`, a ping, a patch, a whole render) and counts the fetches each one causes (one, none, one, one).

## Limits

- **`int` in TypeScript is a `number`**: whole numbers beyond 2^53 lose their last digits. Ids and amounts in cents stay far below that.
- **`PATCH` on a plain JVM.** The JVM's `HttpURLConnection` refuses the method; Android's accepts it. Scripts routed with `POST`, `PUT` and `DELETE` work on both.
- **A path parameter cannot be empty, `.` or `..`.** `fetch` reads those as part of the address, not as a value (`/teams/../members` is `/members`), and other HTTP stacks may. So each client answers such a call itself, as `invalid` with status 0, and sends nothing; a subscription to such a page delivers that answer once and ends.
- **Input rules are not checked by the client.** `min`, `max` and `one_of` are the server's to enforce; a value that breaks one comes back as `invalid`.
- **No retries.** A call is sent once. A subscription is the only thing that tries again.
- **One file, one app.** The Kotlin client's package is `kumi.client`; two Kumi apps in one Android project would need one of them moved.
- A client generated from older specs keeps working against a newer server as long as the scripts it calls kept their fields: a new error arrives as `unexpected` with its `code`, and new output fields are ignored.
