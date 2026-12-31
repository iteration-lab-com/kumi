// The proof for the TypeScript client: run against a served examples/invoicing.
//   bun scenario.ts <the address the server printed>
// Type-checked with tsc first: the assignments and switches below only compile when the
// generated types are the ones the specs declare.
import { KumiClient, KumiError, createKumiClientManager, createKumiHooks, createUseKumiQuery, unwrap } from "./client";
import type { InvoicesAddLineError, InvoicesShowOutput, InvoicesShowError, Result } from "./client";

declare const process: { argv: string[]; exit(code: number): never };

function check(what: string, ok: boolean, got?: unknown): void {
  if (!ok) {
    console.log("FAILED: " + what + (got === undefined ? "" : " · got " + JSON.stringify(got)));
    process.exit(1);
  }
  console.log("ok: " + what);
}

function sleep(ms: number): Promise<void> {
  return new Promise((done) => setTimeout(done, ms));
}

async function until(what: string, test: () => boolean): Promise<void> {
  for (let i = 0; i < 100 && !test(); i++) await sleep(50);
  check(what, test());
}

/** Every error of a script has a name; a switch that forgets one does not compile. */
function describe(e: InvoicesAddLineError): string {
  switch (e) {
    case "not_found": return "no such invoice";
    case "not_a_draft": return "not a draft";
    case "total_too_large": return "too large";
    case "invalid": return "invalid input";
    case "unauthorized": return "sign in";
    case "forbidden": return "not allowed";
    case "bad_request": return "unreadable";
    case "unexpected": return "unexpected";
  }
}

const sessions: (string | null)[] = [];
const client = new KumiClient({ baseUrl: process.argv[2] ?? usage(), onSession: (s) => sessions.push(s) });

// Nobody is signed in: a built-in error, as a value.
const anonymous = await client.invoicesList();
check("signed out, a page answers the typed error `unauthorized`", !anonymous.ok && anonymous.error === "unauthorized" && anonymous.status === 401, anonymous);

// A script with a `limit`: a call over it is the named error `rate_limited`, and until then
// each call got as far as the input rules (the limit counts calls, whatever comes of them).
const tries = [];
for (let i = 0; i < 25; i++) {
  const r = await client.authSignup({ email: "x@example.com", name: "X", password: "short" });
  tries.push(r);
  if (!r.ok && r.error === "rate_limited") break;
}
const limited = tries[tries.length - 1]!;
check(
  "over a script's limit the call is the named error `rate_limited` with status 429",
  !limited.ok && limited.error === "rate_limited" && limited.status === 429 && limited.message === "Too many requests. Try again in a moment." && tries.slice(0, -1).every((r) => !r.ok && r.error === "invalid"),
  limited,
);

// A declared error of the sign-in action, then the sign-in itself.
const nobody = await client.authLogin({ email: "nobody@example.com", password: "invoicing-demo" });
check("an unknown email is the declared error `wrong_login` with its message", !nobody.ok && nobody.error === "wrong_login" && nobody.status === 422 && nobody.message === "Wrong email address or password.", nobody);
const login = await client.authLogin({ email: "ada@example.com", password: "invoicing-demo" });
check("sign in", login.ok && login.value.user_id === 1, login);
check("the client holds the session and handed it to onSession", client.session !== null && sessions.length === 1 && sessions[0] === client.session, sessions);

// A page as data.
const page = await client.invoicesShow({ id: 1 });
check("a page as JSON, typed", page.ok && page.value.invoice.status === "draft" && page.value.invoice.total === 150000 && page.value.lines.length === 2 && page.value.invoice.sent_ms === null && page.value.is_draft, page);

// A script that answers a file: the bytes, with the name and the type it was sent under.
const csv = await client.invoicesLinesCsv({ id: 1 });
check(
  "a script that answers a file returns its bytes, name and type",
  csv.ok && csv.value.name === "invoice-1.csv" && csv.value.type === "text/csv" && new TextDecoder().decode(csv.value.bytes).includes("description,quantity,unit price,amount\r\n"),
  csv.ok ? [csv.value.name, csv.value.type, csv.value.bytes.length] : csv,
);
const noCsv = await client.invoicesLinesCsv({ id: 3 });
check("and its declared error when there is no file to have", !noCsv.ok && noCsv.error === "not_found" && noCsv.status === 404, noCsv);

// A live page: the output now, then again after a change.
const seen: Result<InvoicesShowOutput, InvoicesShowError>[] = [];
const stop = client.watchInvoicesShow({ id: 1 }, (r) => seen.push(r));
await until("a subscription delivers the page as it is when it opens", () => seen.length === 1);
const first = seen[0];
check("that first delivery is the current output", first !== undefined && first.ok && first.value.lines.length === 2, first);
const added = await client.invoicesAddLine({ id: 1, description: "Hosting", quantity: 2, unit_price: 500 });
check("an action with typed input and output", added.ok && added.value.total === 151000 && added.value.id === 1, added);
await until("the subscription delivers the change", () => seen.length === 2);
const second = seen[1];
check("the live update holds the new line and total", second !== undefined && second.ok && second.value.lines.length === 3 && second.value.invoice.total === 151000 && second.value.lines[2]?.description === "Hosting", second);
// A second change on the same stream is pushed as a patch, not as a whole page: it is a push like any other.
const more = await client.invoicesAddLine({ id: 1, description: "Domain", quantity: 1, unit_price: 100 });
check("a second action", more.ok && more.value.total === 151100, more);
await until("the subscription delivers a second change", () => seen.length === 3);
const third = seen[2];
check("the second live update holds both new lines", third !== undefined && third.ok && third.value.lines.length === 4 && third.value.invoice.total === 151100, third);
stop();
await client.invoicesAddLine({ id: 1, description: "After stop", quantity: 1, unit_price: 1 });
await sleep(300);
check("a stopped subscription delivers nothing more", seen.length === 3, seen.length);

// Reactive LiveQuery + createUseKumiQuery (useSyncExternalStore-compatible, deduplicated across subscribers).
const q1 = client.queryInvoicesShow({ id: 1 });
const q2 = client.queryInvoicesShow({ id: 1 });
check("query handles for the same key are deduplicated", q1 === q2);
check("initial snapshot is loading", q1.getSnapshot().status === "loading" && q1.getServerSnapshot().status === "loading");
let ticks = 0;
const unsub1 = q1.subscribe(() => { ticks += 1; });
const unsub2 = q2.subscribe(() => {});
await until("reactive LiveQuery reaches ready", () => q1.getSnapshot().status === "ready");
const snapBefore = q1.getSnapshot();
check("getSnapshot is referentially stable between updates", q1.getSnapshot() === snapBefore);
const countBefore = snapBefore.status === "ready" ? snapBefore.data.lines.length : -1;
await client.invoicesAddLine({ id: 1, description: "Reactive", quantity: 1, unit_price: 250 });
await until("reactive LiveQuery pushes mutation live", () => {
  const s = q1.getSnapshot();
  return s.status === "ready" && s.data.lines.length === countBefore + 1;
});
check("reactive LiveQuery notified subscriber", ticks >= 2, ticks);
// Verify createUseKumiQuery compiles and binds cleanly to React's useSyncExternalStore shape.
const useKumiQuery = createUseKumiQuery({
  useSyncExternalStore: (_sub, getSnap) => getSnap(),
});
const hookSnap = useKumiQuery(q1);
check("createUseKumiQuery reads live typed snapshot", hookSnap.status === "ready" && hookSnap.data.lines.length === countBefore + 1, hookSnap);
check("createUseKumiQuery(null) returns idle without subscribing", useKumiQuery(null).status === "idle");

// Verify useKumiPaginatedQuery conditional skip (null) and resetKey cursor reset.
{
  let cursorsState: unknown[] = [null];
  const refs: { current: unknown }[] = [];
  let refIdx = 0;
  let stateIdx = 0;
  let effects: { fn: () => void | (() => void); deps: readonly unknown[] | undefined }[] = [];
  const fakeReact = {
    useSyncExternalStore: <T>(_s: (fn: () => void) => () => void, g: () => T) => g(),
    useState: <S>(init: S | (() => S)): [S, (next: S | ((prev: S) => S)) => void] => {
      const idx = stateIdx++;
      if (idx === 0) {
        return [
          cursorsState as unknown as S,
          (next: S | ((prev: S) => S)) => {
            cursorsState = (typeof next === "function" ? (next as (p: unknown[]) => unknown[])(cursorsState) : next) as unknown[];
          },
        ];
      }
      const v = typeof init === "function" ? (init as () => S)() : init;
      return [v, () => {}];
    },
    useCallback: <T extends (...args: never[]) => unknown>(fn: T) => fn,
    useRef: <T>(init: T) => {
      const idx = refIdx++;
      if (!refs[idx]) refs[idx] = { current: init };
      return refs[idx] as { current: T };
    },
    useEffect: (fn: () => void | (() => void), deps?: readonly unknown[]) => {
      effects.push({ fn, deps });
    },
  };
  const { useKumiPaginatedQuery } = createKumiHooks(fakeReact);
  const renderPaginated = (enabled: boolean, resetKey: string) => {
    refIdx = 0;
    stateIdx = 0;
    effects = [];
    const asked: (string | null)[] = [];
    const res = useKumiPaginatedQuery(
      (cursor: string | null) => {
        asked.push(cursor);
        return enabled ? q1 : null;
      },
      (page) => ({ items: page.lines, nextCursor: "next-page-2" as string | null }),
      resetKey,
    );
    return { res, asked };
  };
  const skipped = renderPaginated(false, "ch1");
  check("useKumiPaginatedQuery returns idle when makeQuery returns null", skipped.res.status === "idle" && skipped.res.results.length === 0 && !skipped.res.isLoading, skipped.res);
  const page1 = renderPaginated(true, "ch1");
  check("useKumiPaginatedQuery returns canLoadMore with items", page1.res.status === "canLoadMore" && page1.res.results.length === countBefore + 1, page1.res);
  page1.res.loadMore();
  check("loadMore appends next cursor", cursorsState.length === 2 && cursorsState[1] === "next-page-2", cursorsState);
  // Switching resetKey immediately queries only [null] on the same render (no stale cursor flash).
  const switched = renderPaginated(true, "ch2");
  check("changing resetKey immediately drops stale cursors on render", switched.asked.length === 1 && switched.asked[0] === null, switched.asked);
  const cleanups: (() => void)[] = [];
  for (const ef of effects) {
    const c = ef.fn();
    if (typeof c === "function") cleanups.push(c);
  }
  check("resetKey effect resets stored cursors to [null]", cursorsState.length === 1 && cursorsState[0] === null, cursorsState);
  for (const c of cleanups) c();
}
unsub1();
unsub2();
check("unsubscribing last listener evicts cached handle", client.queryInvoicesShow({ id: 1 }) !== q1);
client.queryInvoicesShow({ id: 1 }).close();

// Stale WebSocket onclose race (React StrictMode unmount -> immediate remount before old sock.onclose fires).
{
  const OrigWS = globalThis.WebSocket;
  const sockets: FakeWS[] = [];
  class FakeWS {
    static readonly OPEN = 1;
    readyState = 0;
    sent: string[] = [];
    onopen: (() => void) | null = null;
    onmessage: ((ev: { data: string }) => void) | null = null;
    onclose: (() => void) | null = null;
    onerror: (() => void) | null = null;
    constructor(_url: string) {
      sockets.push(this);
    }
    send(data: string): void {
      this.sent.push(data);
    }
    close(): void {
      this.readyState = 3;
      // Intentionally do NOT fire onclose synchronously; test triggers it after replacement socket is created.
    }
  }
  (globalThis as unknown as { WebSocket: typeof FakeWS }).WebSocket = FakeWS;
  try {
    let sseFallbacks = 0;
    const wsClient = new KumiClient({
      baseUrl: "http://127.0.0.1:1",
      fetch: (() => {
        sseFallbacks += 1;
        return Promise.reject(new Error("unexpected SSE fallback"));
      }) as unknown as typeof fetch,
    });
    const first = wsClient.queryInvoicesShow({ id: 1 });
    const u1 = first.subscribe(() => {});
    u1(); // Closes sockets[0] while CONNECTING; onclose has not fired yet.
    const second = wsClient.queryInvoicesShow({ id: 1 });
    const u2 = second.subscribe(() => {});
    check("stale WS race created replacement socket", sockets.length === 2, sockets.length);
    // Fire delayed onclose on the stale socket after replacement socket is active.
    sockets[0]?.onclose?.();
    // Open the replacement socket and deliver data; it must still be tracked and never fall back to SSE.
    const sock2 = sockets[1]!;
    sock2.readyState = FakeWS.OPEN;
    sock2.onopen?.();
    await sleep(20);
    const subMsg = sock2.sent.map((s) => JSON.parse(s) as { op?: string; id?: string }).find((m) => m.op === "sub");
    check("replacement socket sent sub after stale onclose", subMsg !== undefined && sseFallbacks === 0, { sent: sock2.sent, sseFallbacks });
    if (subMsg?.id) {
      sock2.onmessage?.({
        data: JSON.stringify({
          op: "data",
          id: subMsg.id,
          value: { invoice: { id: 1, title: "WS", customer: "C", status: "draft", total: 0, sent_ms: null }, lines: [] },
        }),
      });
    }
    check("replacement socket delivered live snapshot", second.getSnapshot().status === "ready", second.getSnapshot());
    u2();
  } finally {
    globalThis.WebSocket = OrigWS;
  }
}

// Declared and built-in errors of an action.
const sent = await client.invoicesAddLine({ id: 2, description: "Late", quantity: 1, unit_price: 1 });
check("a declared error is its own value: `not_a_draft`, 409", !sent.ok && sent.error === "not_a_draft" && sent.status === 409 && describe(sent.error) === "not a draft", sent);
const broken = await client.invoicesAddLine({ id: 1, description: "Zero", quantity: 0, unit_price: 1 });
check("a broken input rule is `invalid` with the field in `detail`", !broken.ok && broken.error === "invalid" && broken.status === 422 && broken.detail === "quantity: must be at least 1", broken);
const foreign = await client.invoicesShow({ id: 3 });
check("someone else's invoice is the declared `not_found`", !foreign.ok && foreign.error === "not_found", foreign);
const admin = await client.adminOverview();
check("a page for another role is `forbidden`", !admin.ok && admin.error === "forbidden" && admin.status === 403, admin);

// A session handed to a new client is the same caller.
const again = new KumiClient({ baseUrl: client.baseUrl, session: client.session });
const mine = await again.invoicesList();
check("a saved session signs a new client in", mine.ok && mine.value.invoices.length === 2, mine);

// `unwrap()` returns `value` on ok and throws typed `KumiError` on failure.
const unwrapped = unwrap(mine);
check("unwrap returns value on ok", unwrapped.invoices.length === 2, unwrapped);
let caught: unknown = null;
try {
  unwrap(sent);
} catch (err) {
  caught = err;
}
check(
  "unwrap throws KumiError carrying error/code/status",
  caught instanceof KumiError && caught.error === "not_a_draft" && caught.status === 409 && caught.code === "not_a_draft",
  caught,
);

// `createKumiClientManager` caches singletons by normalized baseUrl, propagates tokens, and disposes cleanly.
const mgr = createKumiClientManager({ session: client.session });
const c1 = mgr.getClient(client.baseUrl + "/");
const c2 = mgr.getClient(client.baseUrl);
check("client manager returns same singleton for normalized baseUrl", c1 === c2);
mgr.setToken("tok-1");
check("client manager propagates static token to cached clients", c1.apiKey === "tok-1");
let dynTok: string | null = "tok-2";
mgr.setTokenProvider(() => dynTok);
const refreshedTok = await c1.refreshAuth();
check("client manager propagates dynamic token provider", refreshedTok === "tok-2", refreshedTok);
c1.setTokenProvider(() => "tok-3");
const directTok = await c1.refreshAuth();
check("client.setTokenProvider overrides provider cleanly", directTok === "tok-3", directTok);
mgr.dispose(client.baseUrl);
const c3 = mgr.getClient(client.baseUrl);
check("dispose evicts client and recreates on next getClient", c3 !== c1);
mgr.dispose();

// Regression (v0.1.24): manager `getClient(url, { apiKey })` honors per-client `apiKey` when no shared token exists.
const keyMgr = createKumiClientManager();
const keyedClient = keyMgr.getClient(client.baseUrl, { apiKey: "per-client-key" });
const resolvedPerClient = await keyedClient.refreshAuth();
check("client manager honors per-client apiKey when manager has no default token", resolvedPerClient === "per-client-key", resolvedPerClient);
keyMgr.dispose();

// Regression (v0.1.24): `useKumiToken(client, token)` updates a new client instance even when `token` stays the same.
{
  const refs: { current: unknown }[] = [];
  let refIdx = 0;
  const hooks = createKumiHooks({
    useSyncExternalStore: (_sub, snap) => snap(),
    useState: (init) => [typeof init === "function" ? (init as () => never)() : init, () => {}],
    useCallback: (fn) => fn,
    useRef: (init) => {
      const i = refIdx++;
      if (!refs[i]) refs[i] = { current: init };
      return refs[i] as { current: never };
    },
    useEffect: (eff) => { eff(); },
  });
  const a = new KumiClient({ baseUrl: client.baseUrl });
  const b = new KumiClient({ baseUrl: client.baseUrl });
  refIdx = 0;
  hooks.useKumiToken(a, "same-jwt");
  check("useKumiToken sets token on initial client", a.apiKey === "same-jwt", a.apiKey);
  refIdx = 0;
  hooks.useKumiToken(b, "same-jwt");
  check("useKumiToken sets same token on swapped client instance", b.apiKey === "same-jwt", b.apiKey);
}

// Sign out.
const out = await client.authLogout();
check("sign out", out.ok && out.value.signed_out && client.session === null && sessions[sessions.length - 1] === null, [out, sessions]);
const after = await client.invoicesList();
check("signed out again", !after.ok && after.error === "unauthorized", after);

// A server that is not there is the catch-all, not an exception.
const gone = await new KumiClient({ baseUrl: "http://127.0.0.1:9" }).invoicesList();
check("an unreachable server is `unexpected` with code `network-error`", !gone.ok && gone.error === "unexpected" && gone.code === "network-error" && gone.status === 0, gone);

// What must not compile.
async function wrong(): Promise<void> {
  // @ts-expect-error quantity is a number
  await client.invoicesAddLine({ id: 1, description: "x", quantity: "2", unit_price: 1 });
  // @ts-expect-error description is required
  await client.invoicesAddLine({ id: 1, quantity: 2, unit_price: 1 });
  const r = await client.invoicesShow({ id: 1 });
  if (r.ok) {
    // @ts-expect-error the output has no such field
    r.value.invoice.nope;
    // @ts-expect-error sent_ms may be null
    const n: number = r.value.invoice.sent_ms;
    void n;
  } else {
    // @ts-expect-error not an error of this script
    if (r.error === "not_a_draft") return;
  }
}
void wrong;

console.log("typescript client: all steps passed");
process.exit(0);

/** The server's address is the one argument: a test server listens wherever the system puts it. */
function usage(): never {
  console.error("usage: bun scenario.ts <the address the server printed, as http://host:port>");
  process.exit(2);
}
