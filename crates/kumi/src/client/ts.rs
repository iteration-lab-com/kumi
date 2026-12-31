//! The TypeScript client: `fetch`, and a stream reader for live pages. No dependency.
use super::{Script, doc_line, quote, scalar};
use crate::spec::{App, Col, OutTy, Seg, Ty};
use std::fmt::Write as _;

const RUNTIME: &str = r##"
/** A call that failed. `error` is one of the script's declared errors, a built-in one
 *  ("invalid", "unauthorized", "forbidden", "bad_request"), or the catch-all "unexpected":
 *  the server could not be reached (`status` 0, `code` "network-error"), or answered something this
 *  client has no name for (`code` is what it sent, or "http-<status>"; a code with a hyphen is never a declared error). */
export type Failed<E extends string> = { ok: false; error: E; code: string; status: number; message: string; detail?: string };
export type Result<T, E extends string> = { ok: true; value: T } | Failed<E>;

/** Error thrown by `unwrap()` when a Kumi call returns `{ ok: false }`. */
export class KumiError<E extends string = string> extends Error {
  readonly error: E;
  readonly code: string;
  readonly status: number;
  readonly detail: string | undefined;

  constructor(failed: Failed<E>) {
    super(failed.message || failed.code);
    this.name = "KumiError";
    this.error = failed.error;
    this.code = failed.code;
    this.status = failed.status;
    this.detail = failed.detail;
  }
}

/** Return `res.value` when `res.ok`, or throw a typed `KumiError` with `error`, `code`, `status`, and `detail`. */
export function unwrap<T, E extends string>(res: Result<T, E>): T {
  if (res.ok) return res.value;
  throw new KumiError(res);
}

/** Snapshot state exposed by a reactive `LiveQuery` (compatible with React `useSyncExternalStore`). */
export type QueryState<T, E extends string> =
  | { status: "idle"; data: undefined; error: undefined }
  | { status: "loading"; data: undefined; error: undefined }
  | { status: "ready"; data: T; error: undefined }
  | { status: "error"; data: T | undefined; error: Failed<E> };

/** A framework-agnostic reactive subscription handle for a Kumi page.
 *  Pass `subscribe`, `getSnapshot`, and `getServerSnapshot` directly to React's `useSyncExternalStore`,
 *  or call `createKumiHooks(React)` / `createUseKumiQuery(React)` once for typed hooks. */
export interface LiveQuery<T, E extends string> {
  readonly key: string;
  readonly live: boolean;
  /** Subscribe to state updates; starts streaming on first subscriber and stops when the last unsubscribes. */
  subscribe: (listener: () => void) => () => void;
  /** Referentially-stable current snapshot (changes identity only when data or error changes). */
  getSnapshot: () => QueryState<T, E>;
  /** Initial SSR snapshot (`status: "loading"`). */
  getServerSnapshot: () => QueryState<T, E>;
  /** Manually trigger a fresh fetch and notify subscribers if the result changed. */
  refresh: () => Promise<Result<T, E>>;
  /** Apply a synchronous optimistic update and return a rollback function (used by `useKumiMutation`). */
  setOptimistic: (updater: (prev: T | undefined) => T | undefined) => () => void;
  /** Immediately stop the underlying stream and clear subscribers. */
  close: () => void;
}

/** Local cache store passed to `useKumiMutation`'s `withOptimisticUpdate`. */
export interface LocalQueryStore {
  getQuery<T, E extends string>(query: LiveQuery<T, E>): T | undefined;
  setQuery<T, E extends string>(query: LiveQuery<T, E>, next: T | ((prev: T | undefined) => T | undefined)): void;
}

export interface ReactSyncExternalStore {
  useSyncExternalStore<T>(
    subscribe: (onStoreChange: () => void) => () => void,
    getSnapshot: () => T,
    getServerSnapshot?: () => T,
  ): T;
}

export interface ReactHooksLike extends ReactSyncExternalStore {
  useState<S>(initialState: S | (() => S)): [S, (next: S | ((prev: S) => S)) => void];
  useCallback<T extends (...args: never[]) => unknown>(fn: T, deps: readonly unknown[]): T;
  useRef<T>(initialValue: T): { current: T };
  useEffect(effect: () => void | (() => void), deps?: readonly unknown[]): void;
}

export interface PaginatedQueryState<Item, E extends string> {
  results: Item[];
  status: "idle" | "loading" | "canLoadMore" | "loadingMore" | "exhausted" | "error";
  isLoading: boolean;
  error: Failed<E> | undefined;
  loadMore: () => void;
  refresh: () => Promise<void>;
}

export interface MutationHandle<I, O, E extends string> {
  mutate: (input: I) => Promise<Result<O, E>>;
  pending: boolean;
  error: Failed<E> | undefined;
  reset: () => void;
}

/** Bind React's `useSyncExternalStore` once to get a typed `useKumiQuery(query)` hook with zero dependencies.
 *  Passing `null` or `undefined` skips subscribing (matching conditional/"skip" queries) while preserving hook order. */
export function createUseKumiQuery(react: ReactSyncExternalStore) {
  return function useKumiQuery<T, E extends string>(query: LiveQuery<T, E> | null | undefined): QueryState<T, E> {
    const sub = query ? query.subscribe : NOOP_SUBSCRIBE;
    const snap = query ? query.getSnapshot : GET_IDLE_SNAPSHOT as () => QueryState<T, E>;
    const serverSnap = query ? query.getServerSnapshot : GET_IDLE_SNAPSHOT as () => QueryState<T, E>;
    return react.useSyncExternalStore(sub, snap, serverSnap);
  };
}

/** Bind React hooks once (`createKumiHooks(React)`) to get Convex-ergonomics typed hooks with zero dependencies:
 *  `useKumiQuery`, `useKumiPaginatedQuery`, and `useKumiMutation` (with synchronous optimistic updates & rollback). */
export function createKumiHooks(react: ReactHooksLike) {
  const useKumiQuery = createUseKumiQuery(react);

  function useKumiMutation<I, O, E extends string>(
    action: (input: I) => Promise<Result<O, E>>,
    options?: { withOptimisticUpdate?: (localStore: LocalQueryStore, input: I) => void },
  ): MutationHandle<I, O, E> {
    const [pending, setPending] = react.useState(false);
    const [error, setError] = react.useState<Failed<E> | undefined>(undefined);
    const optRef = react.useRef(options);
    optRef.current = options;
    const actionRef = react.useRef(action);
    actionRef.current = action;

    const mutate = react.useCallback(async (input: I): Promise<Result<O, E>> => {
      const rollbacks: (() => void)[] = [];
      const store: LocalQueryStore = {
        getQuery: <T, QE extends string>(q: LiveQuery<T, QE>): T | undefined => q.getSnapshot().data,
        setQuery: <T, QE extends string>(q: LiveQuery<T, QE>, next: T | ((prev: T | undefined) => T | undefined)): void => {
          const fn = typeof next === "function" ? (next as (prev: T | undefined) => T | undefined) : () => next;
          rollbacks.push(q.setOptimistic(fn));
        },
      };
      if (optRef.current?.withOptimisticUpdate) {
        optRef.current.withOptimisticUpdate(store, input);
      }
      setPending(true);
      setError(undefined);
      const res = await actionRef.current(input);
      setPending(false);
      if (!res.ok) {
        for (let i = rollbacks.length - 1; i >= 0; i--) rollbacks[i]?.();
        setError(res);
      }
      return res;
    }, []);

    const reset = react.useCallback(() => setError(undefined), []);
    return { mutate, pending, error, reset };
  }

  function useKumiPaginatedQuery<Page, Item, Cursor, E extends string>(
    makeQuery: (cursor: Cursor | null) => LiveQuery<Page, E> | null | undefined,
    extract: (page: Page) => { items: Item[]; nextCursor: Cursor | null },
    resetKey?: unknown,
  ): PaginatedQueryState<Item, E> {
    const [cursors, setCursors] = react.useState<(Cursor | null)[]>([null]);
    const [, setTick] = react.useState(0);
    const prevResetRef = react.useRef<unknown>(resetKey);
    const resetChanged = !Object.is(prevResetRef.current, resetKey);
    const effectiveCursors: (Cursor | null)[] = resetChanged ? [null] : cursors;
    react.useEffect(() => {
      if (!Object.is(prevResetRef.current, resetKey)) {
        prevResetRef.current = resetKey;
        setCursors([null]);
      }
    }, [resetKey]);

    const pagesRef = react.useRef<LiveQuery<Page, E>[]>([]);
    const queries: LiveQuery<Page, E>[] = [];
    for (let i = 0; i < effectiveCursors.length; i++) {
      const q = makeQuery(effectiveCursors[i] ?? null);
      if (q !== null && q !== undefined) queries.push(q);
    }
    pagesRef.current = queries;
    const pageKeys = queries.map((q) => q.key).join("\0");

    react.useEffect(() => {
      if (pagesRef.current.length === 0) return;
      const unsubs = pagesRef.current.map((q) => q.subscribe(() => setTick((t) => t + 1)));
      return () => {
        for (const u of unsubs) u();
      };
    }, [pageKeys]);

    const items: Item[] = [];
    let lastNext: Cursor | null = null;
    let firstError: Failed<E> | undefined = undefined;
    let anyLoading = false;
    let firstLoading = false;

    for (let i = 0; i < queries.length; i++) {
      const q = queries[i];
      if (!q) continue;
      const snap = q.getSnapshot();
      if (snap.status === "idle" || snap.status === "loading") {
        anyLoading = true;
        if (i === 0) firstLoading = true;
      } else if (snap.status === "error") {
        if (firstError === undefined) firstError = snap.error;
        if (snap.data !== undefined) {
          const ex = extract(snap.data);
          items.push(...ex.items);
          lastNext = ex.nextCursor;
        }
      } else {
        const ex = extract(snap.data);
        items.push(...ex.items);
        lastNext = ex.nextCursor;
      }
    }

    const status: PaginatedQueryState<Item, E>["status"] = queries.length === 0
      ? "idle"
      : firstError !== undefined && items.length === 0
        ? "error"
        : firstLoading
          ? "loading"
          : anyLoading
            ? "loadingMore"
            : lastNext !== null
              ? "canLoadMore"
              : "exhausted";

    const nextCursorRef = react.useRef<Cursor | null>(null);
    nextCursorRef.current = lastNext;
    const loadMore = react.useCallback(() => {
      const next = nextCursorRef.current;
      if (next === null) return;
      setCursors((prev) => (prev.includes(next) ? prev : [...prev, next]));
    }, []);
    const refresh = react.useCallback(async () => {
      await Promise.all(pagesRef.current.map((q) => q.refresh()));
    }, []);

    return { results: items, status, isLoading: firstLoading || anyLoading, error: firstError, loadMore, refresh };
  }

  /** Sync a reactive bearer token (e.g. from Clerk / auth state) into a `KumiClient` and any open `/_kumi/ws` connection. */
  function useKumiToken(client: KumiClient | null | undefined, token: string | null | undefined): void {
    const prevRef = react.useRef<{ client: KumiClient; token: string | null } | null>(null);
    react.useEffect(() => {
      if (!client) return;
      const next = token && token.length > 0 ? token : null;
      if (prevRef.current !== null && prevRef.current.client === client && prevRef.current.token === next) return;
      prevRef.current = { client, token: next };
      client.setToken(next);
    }, [client, token]);
  }

  return { useKumiQuery, useKumiPaginatedQuery, useKumiMutation, useKumiToken };
}

/** Cached singleton manager for one or more `KumiClient` instances sharing a reactive bearer token or `getToken` provider. */
export interface KumiClientManager {
  /** Return the cached singleton `KumiClient` for `baseUrl`, creating it on first use. */
  getClient(baseUrl: string, options?: Omit<Options, "baseUrl" | "getToken">): KumiClient;
  /** Update the static bearer token across all managed clients and immediately re-authenticate open `/_kumi/ws` sockets. */
  setToken(token: string | null): void;
  /** Bind or replace the async/sync `getToken` provider across all managed clients and refresh open `/_kumi/ws` sockets. */
  setTokenProvider(getToken: (() => string | null | Promise<string | null>) | undefined): void;
  /** Close and evict one client (by `baseUrl`) or all managed clients. */
  dispose(baseUrl?: string): void;
}

/** Create a singleton `KumiClient` cache by `baseUrl` with shared reactive token / `getToken` binding. */
export function createKumiClientManager(defaults?: Omit<Options, "baseUrl">): KumiClientManager {
  const clients = new Map<string, KumiClient>();
  let sharedToken: string | null = defaults?.apiKey ?? null;
  let sharedGetToken: (() => string | null | Promise<string | null>) | undefined = defaults?.getToken;
  const norm = (url: string): string => url.replace(/\/+$/, "");

  return {
    getClient(baseUrl: string, options?: Omit<Options, "baseUrl" | "getToken">): KumiClient {
      const key = norm(baseUrl);
      const existing = clients.get(key);
      if (existing !== undefined) return existing;
      const client: KumiClient = new KumiClient({
        ...defaults,
        ...options,
        baseUrl: key,
        apiKey: options?.apiKey !== undefined ? options.apiKey : sharedToken,
        getToken: () => (sharedGetToken ? sharedGetToken() : client.apiKey),
      });
      clients.set(key, client);
      return client;
    },
    setToken(token: string | null): void {
      sharedToken = token && token.length > 0 ? token : null;
      for (const c of clients.values()) c.setToken(sharedToken);
    },
    setTokenProvider(getToken: (() => string | null | Promise<string | null>) | undefined): void {
      sharedGetToken = getToken;
      for (const c of clients.values()) {
        if (getToken) void c.refreshAuth();
        else c.setToken(sharedToken);
      }
    },
    dispose(baseUrl?: string): void {
      if (baseUrl !== undefined) {
        const key = norm(baseUrl);
        clients.get(key)?.close();
        clients.delete(key);
        return;
      }
      for (const c of clients.values()) c.close();
      clients.clear();
    },
  };
}

const IDLE_STATE: QueryState<never, never> = Object.freeze({ status: "idle", data: undefined, error: undefined });
const LOADING_STATE: QueryState<never, never> = Object.freeze({ status: "loading", data: undefined, error: undefined });
const NOOP_SUBSCRIBE = (): (() => void) => () => {};
const GET_IDLE_SNAPSHOT = (): QueryState<never, never> => IDLE_STATE;

/** What a call to a script that answers a file returns: the bytes, with the name and the
 *  content type the server sent them under. */
export type FileAnswer = { name: string; type: string; bytes: Uint8Array };

/** The name in a `Content-Disposition` header: the encoded form when there is one. */
function fileName(disposition: string | null): string {
  const encoded = /filename\*=UTF-8''([^;]+)/i.exec(disposition ?? "");
  if (encoded !== null && encoded[1] !== undefined) {
    try {
      return decodeURIComponent(encoded[1]);
    } catch (e) {
      // Not an encoding this reads: the plain form below.
    }
  }
  const plain = /filename="([^"]*)"/i.exec(disposition ?? "");
  return plain !== null && plain[1] !== undefined ? plain[1] : "file";
}

/** Per-call options for `KumiClient` methods (e.g. request cancellation via `AbortSignal`). */
export interface CallOptions {
  signal?: AbortSignal;
}

export interface Options {
  /** Where the app is, without a trailing slash: "https://app.example.com". In a browser, on
   *  a page of the app itself, "" will do. */
  baseUrl: string;
  /** The session to start with: what `onSession` handed out earlier. */
  session?: string | null;
  /** Called when a call signed the caller in (the session cookie's value) or out (null).
   *  Outside a browser this is the session: keep it where the platform keeps secrets. */
  onSession?: (session: string | null) => void;
  /** An API key to call with in place of a session, in an app that takes them: sent as
   *  `Authorization: Bearer <key>` with every call. Never put one into a page a browser loads. */
  apiKey?: string | null;
  /** Async (or sync) bearer token provider for short-lived JWTs (e.g. Clerk `getToken`).
   *  Attaches fresh tokens on HTTP calls (retrying once on 401 when refreshed) and automatically
   *  sends `{ op: "auth", token }` over open `/_kumi/ws` connections on connect, reconnect, or refresh. */
  getToken?: () => string | null | Promise<string | null>;
  /** The `fetch` to use. Default: the global one. */
  fetch?: typeof fetch;
  /** Use a single multiplexed WebSocket (`/_kumi/ws`) for live queries when `WebSocket` is available
   *  (default `true`). Falls back automatically to HTTP SSE if WebSocket is unavailable or fails. */
  websocket?: boolean;
}

type Query = [string, string | number | boolean | null | undefined][];

/** A value as one path segment. */
function seg(v: string | number): string {
  return encodeURIComponent(String(v));
}

/** True for a single encoded path segment that would stray across routes or proxies:
 *  empty, ".", "..", a slash or backslash, a control character, or a percent-encoded form of
 *  any of those (including double-encoded "%2e%2e" or "%2f"). */
function badSegment(raw: string): boolean {
  if (raw === "" || raw === "." || raw === "..") return true;
  let decoded: string;
  try {
    decoded = decodeURIComponent(raw);
  } catch {
    return true;
  }
  if (decoded === "" || decoded === "." || decoded === "..") return true;
  for (let i = 0; i < decoded.length; i++) {
    const ch = decoded.charCodeAt(i);
    if (ch < 0x20 || ch === 0x7f || ch === 0x2f || ch === 0x5c) return true;
  }
  if (/%(?:2f|5c|0[0-9a-f]|1[0-9a-f]|7f)/i.test(decoded)) return true;
  const dots = decoded.replace(/%2e/gi, ".");
  return dots === "." || dots === "..";
}

/** True for a path that `fetch` or a proxy would not send as written: an empty segment,
 *  ".", "..", a slash, backslash, control character, or percent-encoded traversal.
 *  Such a call is answered here, as "invalid", and never sent. */
function strays(path: string): boolean {
  return path !== "/" && path.split("/").slice(1).some(badSegment);
}

function pause(ms: number, signal: AbortSignal): Promise<void> {
  return new Promise((done) => {
    if (signal.aborted) return done();
    const onAbort = (): void => {
      clearTimeout(t);
      done();
    };
    const t = setTimeout(() => {
      signal.removeEventListener("abort", onAbort);
      done();
    }, ms);
    signal.addEventListener("abort", onAbort, { once: true });
  });
}

type NumSpec = { readonly f?: readonly string[]; readonly j?: readonly string[] };
type BadNum = { at: string; kind: "int" | "float" };

/** Where a value holds a number invalid for its schema type: an `int` must be a safe integer
 *  (whole number from -(2^53 - 1) to 2^53 - 1), a `float` must be finite, and opaque `json`
 *  subtrees are skipped. Returns the path and kind of the first bad number, or null. */
function inexact(value: unknown, at: string, norm: string, spec?: NumSpec): BadNum | null {
  if (spec?.j?.includes(norm)) return null;
  if (typeof value === "number") {
    if (spec?.f?.includes(norm)) return Number.isFinite(value) ? null : { at, kind: "float" };
    return Number.isSafeInteger(value) ? null : { at, kind: "int" };
  }
  if (Array.isArray(value)) {
    for (let i = 0; i < value.length; i++) {
      const found = inexact(value[i], at + "[" + i + "]", norm + "[]", spec);
      if (found !== null) return found;
    }
    return null;
  }
  if (typeof value === "object" && value !== null) {
    for (const [k, v] of Object.entries(value)) {
      const nextAt = at === "" ? k : at + "." + k;
      const nextNorm = norm === "" ? k : norm + "." + k;
      const found = inexact(v, nextAt, nextNorm, spec);
      if (found !== null) return found;
    }
  }
  return null;
}

function inexactQuery(query: Query, spec?: NumSpec): BadNum | null {
  for (const [k, v] of query) {
    if (v === null || v === undefined) continue;
    if (spec?.j?.includes(k) || spec?.j?.includes(k + "[]")) continue;
    if (typeof v === "number") {
      if (spec?.f?.includes(k) || spec?.f?.includes(k + "[]")) {
        if (!Number.isFinite(v)) return { at: k, kind: "float" };
      } else if (!Number.isSafeInteger(v)) {
        return { at: k, kind: "int" };
      }
    }
  }
  return null;
}

/** A page that answers this is not going to accept this caller on the next try either. */
function refuses(status: number): boolean {
  return status >= 400 && status < 500 && status !== 408 && status !== 429;
}

export class KumiClient {
  readonly baseUrl: string;
  /** The session cookie's value, when this client holds it. In a browser the browser holds
   *  the cookie and this stays null. */
  session: string | null;
  /** The API key calls are made with, or null. */
  apiKey: string | null;
  private getTokenFn: (() => string | null | Promise<string | null>) | undefined;
  private onSession: ((session: string | null) => void) | undefined;
  private fetchFn: typeof fetch;
  private useWebSocket: boolean;
  private queries = new Map<string, LiveQuery<unknown, string>>();
  private ws: WebSocket | null = null;
  private wsOpen = false;
  private wsEverOpened = false;
  private wsLastToken: string | null = null;
  private wsAuthRefreshing = false;
  private wsAuthPending: { id: string; status: number; body: unknown }[] = [];
  private wsFallback = false;
  private wsReconnectTimer: ReturnType<typeof setTimeout> | null = null;
  private wsBackoff = 1000;
  private wsNextId = 1;
  private wsSubs = new Map<string, { path: string; query: string; onData: (v: unknown) => void; onErr: (status: number, body: unknown) => void; fallback: () => void }>();

  constructor(options: Options) {
    this.baseUrl = options.baseUrl.replace(/\/+$/, "");
    this.session = options.session ?? null;
    this.apiKey = options.apiKey && options.apiKey.length > 0 ? options.apiKey : null;
    this.getTokenFn = options.getToken;
    this.onSession = options.onSession;
    this.fetchFn = options.fetch ?? ((input, init) => fetch(input, init));
    this.useWebSocket = options.websocket !== false;
  }

  /** Update the bearer token and re-authenticate any open `/_kumi/ws` connection immediately. */
  setToken(token: string | null): void {
    const normalized = token && token.length > 0 ? token : null;
    this.apiKey = normalized;
    this.syncWsToken(normalized);
    if (normalized !== null && this.ws === null && this.wsReconnectTimer === null && this.wsSubs.size > 0 && this.canUseWs()) {
      this.wsBackoff = 1000;
      this.ensureWs();
    }
  }

  /** Resolve a relative Kumi file URL (e.g. `/_kumi/files/...`) against `baseUrl`; absolute `http(s)://` URLs pass through unchanged.
   *  Rejects protocol-relative URLs (`//...`), non-http(s) schemes (`javascript:`, `data:`), and path traversal segments (`..`, `%2e%2e`, `%2f`). */
  fileUrl(path: string): string {
    if (!path) return "";
    if (/^https?:\/\//i.test(path)) return path;
    if (path.startsWith("//") || /^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(path)) return "";
    const rel = path.startsWith("/") ? path : `/${path}`;
    const q = rel.indexOf("?");
    const h = rel.indexOf("#");
    const end = q >= 0 && h >= 0 ? Math.min(q, h) : q >= 0 ? q : h;
    const pathOnly = end >= 0 ? rel.slice(0, end) : rel;
    if (strays(pathOnly)) return "";
    return this.baseUrl ? `${this.baseUrl}${rel}` : rel;
  }

  /** Replace (or clear) the async/sync bearer token provider and refresh any open `/_kumi/ws` connection. */
  setTokenProvider(getToken: (() => string | null | Promise<string | null>) | undefined): void {
    this.getTokenFn = getToken;
    if (getToken) {
      if (this.ws === null && this.wsReconnectTimer === null && this.wsSubs.size > 0 && this.canUseWs()) {
        this.wsBackoff = 1000;
        this.ensureWs();
      } else {
        void this.refreshAuth();
      }
    } else {
      this.syncWsToken(this.apiKey);
    }
  }

  /** Close all cached live queries and tear down any open `/_kumi/ws` socket or reconnect timer. */
  close(): void {
    for (const q of Array.from(this.queries.values())) q.close();
    this.queries.clear();
    if (this.wsReconnectTimer !== null) {
      clearTimeout(this.wsReconnectTimer);
      this.wsReconnectTimer = null;
    }
    this.wsSubs.clear();
    this.wsAuthPending = [];
    this.wsAuthRefreshing = false;
    this.wsBackoff = 1000;
    if (this.ws !== null) {
      const s = this.ws;
      this.ws = null;
      this.wsOpen = false;
      this.wsLastToken = null;
      try {
        s.close();
      } catch {
        // ignore
      }
    }
  }

  /** Re-fetch the token from `getToken` (if configured) and push `{ op: "auth", token }` on an open WebSocket if it changed. */
  async refreshAuth(): Promise<string | null> {
    const tok = await this.resolveToken();
    this.syncWsToken(tok);
    if (tok !== null && this.ws === null && this.wsReconnectTimer === null && this.wsSubs.size > 0 && this.canUseWs()) {
      this.wsBackoff = 1000;
      this.ensureWs();
    }
    return tok;
  }

  private syncWsToken(token: string | null): void {
    if (this.ws !== null && this.wsOpen && token !== this.wsLastToken) {
      this.wsLastToken = token;
      try {
        this.ws.send(JSON.stringify({ op: "auth", token: token ?? "" }));
      } catch {
        // ignore close race
      }
    }
  }

  private async resolveToken(): Promise<string | null> {
    if (this.getTokenFn) {
      const tok = await this.getTokenFn();
      const normalized = tok && tok.length > 0 ? tok : null;
      this.syncWsToken(normalized);
      return normalized;
    }
    return this.apiKey;
  }

  private canUseWs(): boolean {
    if (!this.useWebSocket || this.wsFallback || typeof WebSocket === "undefined") return false;
    // Outside a browser, an explicit cookie `session` string cannot be attached to standard WebSocket headers;
    // keep SSE fetch (which sends the Cookie header) while browsers (automatic cookies) and Bearer tokens use WS.
    if (this.session !== null && typeof window === "undefined") return false;
    return true;
  }

  private wsUrl(): string {
    if (this.baseUrl === "" && typeof location !== "undefined") {
      const proto = location.protocol === "https:" ? "wss:" : "ws:";
      return proto + "//" + location.host + "/_kumi/ws";
    }
    return this.baseUrl.replace(/^http:\/\//i, "ws://").replace(/^https:\/\//i, "wss://") + "/_kumi/ws";
  }

  private ensureWs(): void {
    if (this.ws !== null || this.wsSubs.size === 0 || !this.canUseWs()) return;
    let sock: WebSocket;
    try {
      sock = new WebSocket(this.wsUrl());
    } catch {
      this.wsFallback = true;
      for (const s of Array.from(this.wsSubs.values())) s.fallback();
      this.wsSubs.clear();
      return;
    }
    this.ws = sock;
    this.wsOpen = false;
    sock.onopen = () => {
      if (this.ws !== sock) return;
      this.wsEverOpened = true;
      this.wsBackoff = 1000;
      void (async () => {
        const tok = await this.resolveToken().catch(() => this.apiKey);
        if (this.ws !== sock || sock.readyState !== WebSocket.OPEN) return;
        this.wsOpen = true;
        this.wsLastToken = tok;
        if (tok !== null && tok !== "") {
          sock.send(JSON.stringify({ op: "auth", token: tok }));
        }
        for (const [id, sub] of this.wsSubs) {
          sock.send(JSON.stringify({ op: "sub", id, path: sub.path, query: sub.query }));
        }
      })();
    };
    sock.onmessage = (ev) => {
      if (this.ws !== sock) return;
      if (typeof ev.data !== "string") return;
      let parsed: unknown;
      try {
        parsed = JSON.parse(ev.data);
      } catch {
        return;
      }
      if (typeof parsed !== "object" || parsed === null) return;
      const msg = parsed as { op?: unknown; id?: unknown; value?: unknown; status?: unknown; body?: unknown; message?: unknown };
      if (typeof msg.id !== "string" || msg.id === "") return;
      const subId = msg.id;
      const sub = this.wsSubs.get(subId);
      if (!sub) return;
      if (msg.op === "data") {
        sub.onData(msg.value);
      } else if (msg.op === "err") {
        const st = typeof msg.status === "number" ? msg.status : 500;
        const errBody = msg.body ?? { message: typeof msg.message === "string" ? msg.message : "error" };
        if (st === 401 && this.getTokenFn) {
          this.wsAuthPending.push({ id: subId, status: st, body: errBody });
          if (this.wsAuthRefreshing) return;
          this.wsAuthRefreshing = true;
          const prev = this.wsLastToken;
          void (async () => {
            let refreshed = false;
            try {
              const next = await this.getTokenFn?.();
              const normalized = next && next.length > 0 ? next : null;
              if (normalized && normalized !== prev && this.ws === sock && this.wsOpen) {
                this.wsLastToken = normalized;
                sock.send(JSON.stringify({ op: "auth", token: normalized }));
                refreshed = true;
              }
            } catch {
              // fall through to report original 401s
            } finally {
              const pending = this.wsAuthPending;
              this.wsAuthPending = [];
              this.wsAuthRefreshing = false;
              if (!refreshed) {
                for (const p of pending) {
                  this.wsSubs.get(p.id)?.onErr(p.status, p.body);
                }
              }
            }
          })();
          return;
        }
        sub.onErr(st, errBody);
      }
    };
    sock.onclose = (ev?: { code?: number; reason?: string }) => {
      if (this.ws !== sock) return;
      this.ws = null;
      this.wsOpen = false;
      this.wsLastToken = null;
      this.wsAuthPending = [];
      this.wsAuthRefreshing = false;
      if (!this.wsEverOpened && this.wsSubs.size > 0) {
        // Initial handshake failed (e.g. proxy without WS upgrade): fall back transparently to HTTP SSE.
        this.wsFallback = true;
        for (const s of Array.from(this.wsSubs.values())) s.fallback();
        this.wsSubs.clear();
        return;
      }
      const code = typeof ev?.code === "number" ? ev.code : 1006;
      const reason = typeof ev?.reason === "string" && ev.reason.length > 0 ? ev.reason : "connection closed";
      if (code === 4403 || code === 1008 || ((code === 4401 || code === 4001) && !this.getTokenFn)) {
        const status = code === 4403 || code === 1008 ? 403 : 401;
        const errCode = status === 403 ? "forbidden" : "unauthorized";
        for (const [id] of Array.from(this.wsSubs.entries())) {
          this.wsSubs.get(id)?.onErr(status, { error: errCode, message: reason });
        }
        return;
      }
      if (this.wsSubs.size > 0 && this.wsReconnectTimer === null) {
        const wait = this.wsBackoff;
        this.wsBackoff = Math.min(this.wsBackoff * 2, 30000);
        this.wsReconnectTimer = setTimeout(() => {
          this.wsReconnectTimer = null;
          this.ensureWs();
        }, wait);
      }
    };
    sock.onerror = () => {
      // `onclose` follows and handles fallback or reconnect.
    };
  }

  private wsSubscribe(
    path: string,
    query: Query,
    onData: (v: unknown) => void,
    onErr: (status: number, body: unknown) => void,
    fallback: () => void,
  ): () => void {
    const id = "s" + String(this.wsNextId++);
    const pairs: string[] = [];
    for (const [k, v] of query) {
      if (v !== null && v !== undefined) pairs.push(encodeURIComponent(k) + "=" + encodeURIComponent(String(v)));
    }
    const qs = pairs.join("&");
    this.wsSubs.set(id, { path, query: qs, onData, onErr, fallback });
    this.ensureWs();
    if (this.ws !== null && this.wsOpen) {
      this.ws.send(JSON.stringify({ op: "sub", id, path, query: qs }));
    }
    return () => {
      const existed = this.wsSubs.delete(id);
      if (existed && this.ws !== null && this.wsOpen) {
        try {
          this.ws.send(JSON.stringify({ op: "unsub", id }));
        } catch {
          // ignore close race
        }
      }
      if (this.wsSubs.size === 0) {
        if (this.wsReconnectTimer !== null) {
          clearTimeout(this.wsReconnectTimer);
          this.wsReconnectTimer = null;
        }
        if (this.ws !== null) {
          const s = this.ws;
          this.ws = null;
          this.wsOpen = false;
          this.wsLastToken = null;
          try {
            s.close();
          } catch {
            // ignore
          }
        }
      }
    };
  }

  private async send(method: string, path: string, query: Query, body: unknown, accept: string, signal?: AbortSignal): Promise<Response> {
    const attempt = async (token: string | null): Promise<Response> => {
      let url = this.baseUrl + path;
      const pairs: string[] = [];
      for (const [k, v] of query) {
        if (v !== null && v !== undefined) pairs.push(encodeURIComponent(k) + "=" + encodeURIComponent(String(v)));
      }
      if (pairs.length > 0) url += "?" + pairs.join("&");
      const headers: Record<string, string> = { accept };
      if (body !== undefined) headers["content-type"] = "application/json";
      // The session under both names of its cookie: a server in production reads the `__Host-` one, one in development the plain one.
      if (this.session !== null) headers["cookie"] = "__Host-kumi_session=" + this.session + "; kumi_session=" + this.session;
      if (token !== null && token !== "") headers["authorization"] = "Bearer " + token;
      const init: RequestInit = { method, headers };
      if (body !== undefined) init.body = JSON.stringify(body);
      if (signal) init.signal = signal;
      return this.fetchFn(url, init);
    };
    const firstToken = await this.resolveToken();
    let res = await attempt(firstToken);
    if (res.status === 401 && this.getTokenFn && !signal?.aborted) {
      try {
        const refreshed = await this.resolveToken();
        if (refreshed !== null && refreshed !== firstToken && !signal?.aborted) {
          res = await attempt(refreshed);
        }
      } catch {
        // Keep the original 401 response if token refresh failed.
      }
    }
    const h = res.headers as unknown as { getSetCookie?: () => string[] };
    const one = res.headers.get("set-cookie");
    const cookies = typeof h.getSetCookie === "function" ? h.getSetCookie() : one === null ? [] : [one];
    // A server in production sets `__Host-kumi_session` and ends the cookie of the plain name in the same answer: the first one counts.
    let matched: string | undefined;
    for (const prefix of ["__Host-kumi_session=", "kumi_session="]) {
      for (const line of cookies) {
        if (line.startsWith(prefix)) {
          matched = line.slice(prefix.length).split(";")[0] ?? "";
          break;
        }
        const re = prefix.startsWith("__Host-") ? /(?:^|,\s*)__Host-kumi_session=([^;,]*)/ : /(?:^|,\s*)kumi_session=([^;,]*)/;
        const m = re.exec(line);
        if (m !== null && m[1] !== undefined) {
          matched = m[1];
          break;
        }
      }
      if (matched !== undefined) break;
    }
    if (matched !== undefined) {
      const next = matched === "" ? null : matched;
      if (next !== this.session) {
        this.session = next;
        if (this.onSession) this.onSession(next);
      }
    }
    return res;
  }

  private async call<T, E extends string>(
    known: readonly E[],
    method: string,
    path: string,
    query: Query,
    body: unknown,
    file = false,
    inNum?: NumSpec | undefined,
    outNum?: NumSpec | undefined,
    signal?: AbortSignal | undefined,
    pathInts?: readonly [string, number][] | undefined,
  ): Promise<Result<T, E>> {
    const unexpected = known[known.length - 1] as E;
    if (signal?.aborted) {
      return { ok: false, error: unexpected, code: "request-aborted", status: 0, message: "request aborted" };
    }
    if (strays(path)) {
      const message = "a path parameter is empty, \".\" or \"..\": nothing was sent";
      return { ok: false, error: ("invalid" as string) as E, code: "invalid", status: 0, message };
    }
    // A number this client cannot hold exactly (or a non-finite float) is not sent: the server would get another one.
    const badPathInt = pathInts?.find(([, v]) => !Number.isSafeInteger(v));
    const sent = (badPathInt ? { at: badPathInt[0], kind: "int" as const } : null) ?? inexact(body, "", "", inNum) ?? inexactQuery(query, inNum);
    if (sent !== null) {
      const detail =
        sent.kind === "float"
          ? sent.at + ": must be a finite number"
          : sent.at + ": must be a whole number from -(2^53 - 1) to 2^53 - 1 (what a JavaScript number holds exactly)";
      return { ok: false, error: "invalid" as E, code: "invalid", status: 0, message: detail, detail };
    }
    let status = 0;
    let text = "";
    try {
      const res = await this.send(method, path, query, body, "application/json", signal);
      status = res.status;
      if (file && status >= 200 && status < 300) {
        // A script that answers a file: its bytes, and what the headers say it is.
        const bytes = new Uint8Array(await res.arrayBuffer());
        const type = ((res.headers.get("content-type") ?? "").split(";")[0] ?? "").trim();
        const answer: FileAnswer = { name: fileName(res.headers.get("content-disposition")), type, bytes };
        return { ok: true, value: answer as unknown as T };
      }
      if (status === 204) {
        return { ok: true, value: {} as T };
      }
      text = await res.text();
    } catch (e) {
      const code = signal?.aborted ? "request-aborted" : "network-error";
      return { ok: false, error: unexpected, code, status: 0, message: String(e) };
    }
    let json: unknown = null;
    try {
      json = JSON.parse(text);
    } catch (e) {
      json = null;
    }
    if (status >= 200 && status < 300) {
      if (typeof json !== "object" || json === null || Array.isArray(json)) {
        return { ok: false, error: unexpected, code: "decode-error", status, message: text.slice(0, 200) || "invalid JSON response" };
      }
      // JSON.parse has already rounded such a number; what it was cannot be given back.
      const lost = inexact(json, "", "", outNum);
      if (lost !== null) {
        return { ok: false, error: unexpected, code: "decode-error", status, message: "`" + lost.at + "` is a whole number beyond 2^53 - 1, which a JavaScript number does not hold exactly" };
      }
      return { ok: true, value: json as T };
    }
    const j = (typeof json === "object" && json !== null && !Array.isArray(json) ? json : {}) as { error?: unknown; message?: unknown; detail?: unknown };
    const code = typeof j.error === "string" ? j.error : "http-" + status;
    const at = (known as readonly string[]).indexOf(code);
    const failed: Failed<E> = {
      ok: false,
      error: at >= 0 && at < known.length - 1 ? (known[at] as E) : unexpected,
      code,
      status,
      message: typeof j.message === "string" ? j.message : text.slice(0, 200),
    };
    if (typeof j.detail === "string") failed.detail = j.detail;
    return failed;
  }

  /** Keep a live page's output up to date. The page is fetched once the stream is open (the
   *  stream is subscribed before the server answers, so no change falls in between), and
   *  again after every push. `onChange` gets each result that differs from the one before.
   *  A stream that ends is opened again; a page that refuses the caller is reported once, as
   *  the error of an ordinary call, and the subscription stops. */
  private watch<T, E extends string>(
    known: readonly E[],
    path: string,
    query: Query,
    get: () => Promise<Result<T, E>>,
    onChange: (result: Result<T, E>) => void,
  ): () => void {
    if (strays(path)) {
      // Nothing to subscribe to: the typed call says why, without sending anything.
      let cancelled = false;
      void get().then((r) => {
        if (!cancelled) onChange(r);
      });
      return () => {
        cancelled = true;
      };
    }
    let stopSse: (() => void) | null = null;
    let stopped = false;
    const startSse = (): void => {
      if (stopped || stopSse !== null) return;
      stopSse = this.watchSse(path, query, get, onChange);
    };
    if (this.canUseWs()) {
      const unexpected = known[known.length - 1] as E;
      let lastWs: string | null = null;
      const unsubWs = this.wsSubscribe(
        path,
        query,
        (value) => {
          if (stopped) return;
          const r: Result<T, E> = { ok: true, value: value as T };
          const text = JSON.stringify(r);
          if (text !== lastWs) {
            lastWs = text;
            onChange(r);
          }
        },
        (status, body) => {
          if (stopped) return;
          const j = (typeof body === "object" && body !== null ? body : {}) as { error?: unknown; message?: unknown; detail?: unknown };
          const code = typeof j.error === "string" ? j.error : "http-" + status;
          const at = (known as readonly string[]).indexOf(code);
          const failed: Failed<E> = {
            ok: false,
            error: at >= 0 && at < known.length - 1 ? (known[at] as E) : unexpected,
            code,
            status,
            message: typeof j.message === "string" ? j.message : typeof body === "string" ? body.slice(0, 200) : code,
          };
          if (typeof j.detail === "string") failed.detail = j.detail;
          onChange(failed);
        },
        startSse,
      );
      return () => {
        stopped = true;
        unsubWs();
        if (stopSse !== null) {
          stopSse();
          stopSse = null;
        }
      };
    }
    return this.watchSse(path, query, get, onChange);
  }

  private watchSse<T, E extends string>(path: string, query: Query, get: () => Promise<Result<T, E>>, onChange: (result: Result<T, E>) => void): () => void {
    const stop = new AbortController();
    let activeReader: ReadableStreamDefaultReader<Uint8Array> | null = null;
    let last: string | null = null;
    const refresh = async (): Promise<void> => {
      const r = await get();
      if (stop.signal.aborted) return;
      const text = JSON.stringify(r);
      if (text !== last) {
        last = text;
        onChange(r);
      }
      if (!r.ok && refuses(r.status)) stop.abort();
    };
    const run = async (): Promise<void> => {
      let backoff = 1000;
      while (!stop.signal.aborted) {
        let wait = backoff;
        try {
          const res = await this.send("GET", path, query, undefined, "text/event-stream, application/json", stop.signal);
          if (stop.signal.aborted) {
            void res.body?.cancel().catch(() => {});
            break;
          }
          if (res.status === 200 && res.body !== null && (res.headers.get("content-type") ?? "").includes("text/event-stream")) {
            backoff = 1000;
            wait = 1000;
            await refresh();
            if (stop.signal.aborted) {
              void res.body.cancel().catch(() => {});
              break;
            }
            const reader = res.body.getReader();
            activeReader = reader;
            const decoder = new TextDecoder();
            let buffer = "";
            let pushed = false;
            try {
              for (;;) {
                const { done, value } = await reader.read();
                if (done || stop.signal.aborted) break;
                buffer += decoder.decode(value, { stream: true });
                let nl = buffer.indexOf("\n");
                while (nl >= 0 && !stop.signal.aborted) {
                  const line = buffer.slice(0, nl).replace(/\r$/, "");
                  buffer = buffer.slice(nl + 1);
                  if (line === "") {
                    if (pushed) {
                      pushed = false;
                      await refresh();
                    }
                  } else if (line.startsWith("event:")) {
                    const name = line.slice(6).trim();
                    pushed = name === "html" || name === "patch";
                  } else if (line.startsWith("retry:")) {
                    const ms = parseInt(line.slice(6), 10);
                    if (ms > 0) wait = ms;
                  }
                  nl = buffer.indexOf("\n");
                }
              }
            } finally {
              if (activeReader === reader) activeReader = null;
              if (stop.signal.aborted) await reader.cancel().catch(() => {});
              reader.releaseLock();
            }
          } else {
            await res.text().catch(() => "");
            // Refused. The typed call says why; a page that refuses the caller ends the subscription there.
            if (refuses(res.status)) await refresh();
            backoff = Math.min(backoff * 2, 60000);
            wait = backoff;
          }
        } catch (e) {
          backoff = Math.min(backoff * 2, 60000);
          wait = backoff;
        }
        await pause(wait, stop.signal);
      }
    };
    void run();
    return () => {
      stop.abort();
      if (activeReader !== null) {
        const r = activeReader;
        activeReader = null;
        void r.cancel().catch(() => {});
      }
    };
  }

  /** Return a ref-counted, deduplicated reactive `LiveQuery` for a page. Multiple subscribers
   *  for the same key share one SSE stream (for live pages) or fetch, and clean up automatically
   *  when the last subscriber unsubscribes. */
  private liveQuery<T, E extends string>(
    known: readonly E[],
    path: string,
    query: Query,
    live: boolean,
    get: () => Promise<Result<T, E>>,
  ): LiveQuery<T, E> {
    const pairs = query
      .filter(([, v]) => v !== null && v !== undefined)
      .map(([k, v]) => encodeURIComponent(k) + "=" + encodeURIComponent(String(v)))
      .join("&");
    const key = pairs.length > 0 ? path + "?" + pairs : path;
    const existing = this.queries.get(key);
    if (existing !== undefined) return existing as unknown as LiveQuery<T, E>;

    let state: QueryState<T, E> = LOADING_STATE as QueryState<T, E>;
    let serverState: QueryState<T, E> = LOADING_STATE as QueryState<T, E>;
    let serverGen = 0;
    let lastJson: string | null = null;
    const listeners = new Set<() => void>();
    let stopWatch: (() => void) | null = null;
    let closed = false;

    const notify = (): void => {
      for (const fn of Array.from(listeners)) fn();
    };

    const emit = (r: Result<T, E>): void => {
      if (closed) return;
      const nextJson = JSON.stringify(r);
      if (nextJson === lastJson) return;
      lastJson = nextJson;
      serverGen += 1;
      if (r.ok) {
        state = { status: "ready", data: r.value, error: undefined };
      } else {
        state = { status: "error", data: serverState.data, error: r };
      }
      serverState = state;
      notify();
    };

    const refresh = async (): Promise<Result<T, E>> => {
      const r = await get();
      if (!closed) emit(r);
      return r;
    };

    const setOptimistic = (updater: (prev: T | undefined) => T | undefined): (() => void) => {
      const genAtStart = serverGen;
      const next = updater(state.data);
      if (next !== undefined) {
        state = { status: "ready", data: next, error: undefined };
        notify();
      }
      return () => {
        if (serverGen === genAtStart && state !== serverState) {
          state = serverState;
          notify();
        }
      };
    };

    const stop = (): void => {
      if (stopWatch !== null) {
        stopWatch();
        stopWatch = null;
      }
    };

    const handle: LiveQuery<T, E> = {
      key,
      live,
      subscribe: (listener: () => void): (() => void) => {
        closed = false;
        const wasEmpty = listeners.size === 0;
        listeners.add(listener);
        if (wasEmpty) {
          if (live) {
            stopWatch = this.watch(known, path, query, get, emit);
          } else {
            void refresh();
          }
        }
        return () => {
          listeners.delete(listener);
          if (listeners.size === 0) {
            stop();
            this.queries.delete(key);
          }
        };
      },
      getSnapshot: () => state,
      getServerSnapshot: () => LOADING_STATE as QueryState<T, E>,
      refresh,
      setOptimistic,
      close: () => {
        closed = true;
        listeners.clear();
        stop();
        this.queries.delete(key);
      },
    };
    this.queries.set(key, handle as unknown as LiveQuery<unknown, string>);
    return handle;
  }
"##;

/// What a client needs to send a file, written when some script takes one.
const FILES: &str = r#"
/**
 * A file as a call sends it: inside the JSON body, as base64. That fits small files: the
 * whole body is bound by the server's limit for a body (a megabyte unless it was raised).
 * For a larger one post a form (`multipart/form-data`) to the same address.
 */
export interface KumiFile {
  name: string;
  /** The content type, as far as the sender knows it. The server goes by the bytes where they say. */
  type?: string;
  base64: string;
}

/** An `KumiFile` from bytes, or from a browser's `File` or `Blob` (whose name and type are taken unless given). */
export async function kumiFile(from: Blob | ArrayBuffer | Uint8Array, name?: string, type?: string): Promise<KumiFile> {
  const blob = typeof Blob !== "undefined" && from instanceof Blob ? from : undefined;
  const bytes = blob ? new Uint8Array(await blob.arrayBuffer()) : from instanceof Uint8Array ? from : new Uint8Array(from as ArrayBuffer);
  let text = "";
  for (let i = 0; i < bytes.length; i += 0x8000) text += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  const named = (blob as { name?: string } | undefined)?.name;
  const file: KumiFile = { name: name ?? named ?? "file", base64: btoa(text) };
  const kind = type ?? (blob && blob.type ? blob.type : undefined);
  if (kind) file.type = kind;
  return file;
}
"#;

fn ty(t: Ty) -> &'static str {
    scalar(t, "number", "number", "string", "boolean", "unknown")
}

fn is_ts_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else { return false };
    (first.is_ascii_alphabetic() || first == '_' || first == '$') && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
}

fn ts_prop(name: &str) -> String {
    if is_ts_ident(name) { name.to_string() } else { quote(name, false) }
}

fn ts_access(obj: &str, name: &str) -> String {
    if is_ts_ident(name) { format!("{obj}.{name}") } else { format!("{obj}[{}]", quote(name, false)) }
}

const CLIENT_MEMBERS: &[&str] = &[
    "constructor",
    "baseUrl",
    "session",
    "apiKey",
    "getTokenFn",
    "onSession",
    "fetchFn",
    "useWebSocket",
    "queries",
    "ws",
    "wsOpen",
    "wsEverOpened",
    "wsLastToken",
    "wsAuthRefreshing",
    "wsAuthPending",
    "wsFallback",
    "wsReconnectTimer",
    "wsBackoff",
    "wsNextId",
    "wsSubs",
    "setToken",
    "fileUrl",
    "setTokenProvider",
    "close",
    "refreshAuth",
    "syncWsToken",
    "resolveToken",
    "canUseWs",
    "wsUrl",
    "ensureWs",
    "wsSubscribe",
    "send",
    "call",
    "watch",
    "watchSse",
    "liveQuery",
    "streamAction",
];

fn method_ident(name: &str) -> String {
    if CLIENT_MEMBERS.contains(&name) { format!("{name}_") } else { name.to_string() }
}

fn row(w: &mut String, name: &str, cols: &[Col]) {
    let _ = writeln!(w, "export interface {name} {{");
    for c in cols {
        let _ = writeln!(w, "  {}: {}{};", ts_prop(&c.name), ty(c.ty), if c.nullable { " | null" } else { "" });
    }
    let _ = writeln!(w, "}}");
}

/// The path as a template literal over `input`.
fn path(s: &Script) -> String {
    let mut p = String::from("`");
    for g in &s.spec.path {
        match g {
            Seg::Lit(l) => {
                p.push('/');
                p.push_str(&l.replace('\\', "\\\\").replace('`', "\\`").replace("${", "\\${"));
            }
            Seg::Param(name) => {
                let wire = s.spec.input.iter().find(|f| &f.name == name).map_or(name.as_str(), |f| f.wire_name());
                let _ = write!(p, "/${{seg({})}}", ts_access("input", wire));
            }
        }
    }
    if s.spec.path.is_empty() {
        p.push('/');
    }
    p.push('`');
    p
}

const RUNTIME_SSE_TYPES: &str = r#"
/** One event yielded by a `format = "sse"` streaming action (`stream<Action>`). */
export interface SseEvent {
  event: string;
  data: string;
}

/** Options for calling a `format = "sse"` streaming action (`stream<Action>`). */
export interface SseStreamOptions {
  /** Invoked immediately for every mid-stream SSE event (e.g. `delta` tokens). */
  onEvent?: (ev: SseEvent) => void;
  signal?: AbortSignal;
}
"#;

const RUNTIME_SSE_METHOD: &str = r#"
  /** Call a `format = "sse"` streaming action: delivers mid-stream events via `options.onEvent`
   *  and resolves with the typed `event: done` payload (or typed `Failed<E>` error). */
  private async streamAction<T, E extends string>(
    known: readonly E[],
    method: string,
    path: string,
    body: unknown,
    options?: SseStreamOptions,
    inNum?: NumSpec | undefined,
  ): Promise<Result<T, E>> {
    const unexpected = known[known.length - 1] as E;
    if (options?.signal?.aborted) {
      return { ok: false, error: unexpected, code: "request-aborted", status: 0, message: "request aborted" };
    }
    if (strays(path)) {
      return { ok: false, error: ("invalid" as string) as E, code: "invalid", status: 0, message: "a path parameter is empty, \".\" or \"..\": nothing was sent" };
    }
    const sent = inexact(body, "", "", inNum);
    if (sent !== null) {
      const detail =
        sent.kind === "float"
          ? sent.at + ": must be a finite number"
          : sent.at + ": must be a whole number from -(2^53 - 1) to 2^53 - 1 (what a JavaScript number holds exactly)";
      return { ok: false, error: "invalid" as E, code: "invalid", status: 0, message: detail, detail };
    }
    const parseErr = (status: number, text: string): Failed<E> => {
      let json: unknown = null;
      try { json = JSON.parse(text); } catch { json = null; }
      const j = (typeof json === "object" && json !== null ? json : {}) as { error?: unknown; message?: unknown; detail?: unknown };
      const code = typeof j.error === "string" ? j.error : "http-" + status;
      const at = (known as readonly string[]).indexOf(code);
      const failed: Failed<E> = {
        ok: false,
        error: at >= 0 && at < known.length - 1 ? (known[at] as E) : unexpected,
        code,
        status,
        message: typeof j.message === "string" ? j.message : text.slice(0, 200),
      };
      if (typeof j.detail === "string") failed.detail = j.detail;
      return failed;
    };
    let res: Response;
    try {
      res = await this.send(method, path, [], body, "text/event-stream, application/json", options?.signal);
    } catch (e) {
      const code = options?.signal?.aborted ? "request-aborted" : "network-error";
      return { ok: false, error: unexpected, code, status: 0, message: String(e) };
    }
    const ctype = res.headers.get("content-type") ?? "";
    if (res.status < 200 || res.status >= 300 || !ctype.includes("text/event-stream") || res.body === null) {
      const text = await res.text().catch(() => "");
      if (res.status >= 200 && res.status < 300) {
        try { return { ok: true, value: JSON.parse(text) as T }; } catch { return parseErr(res.status, text); }
      }
      return parseErr(res.status, text);
    }
    const reader = res.body.getReader();
    const decoder = new TextDecoder();
    let buffer = "";
    let evName = "message";
    let dataLines: string[] = [];
    let finalRes: Result<T, E> | null = null;
    const flush = (): void => {
      if (dataLines.length === 0) {
        evName = "message";
        return;
      }
      const data = dataLines.join("\n");
      const name = evName;
      evName = "message";
      dataLines = [];
      if (name === "done") {
        try { finalRes = { ok: true, value: JSON.parse(data) as T }; } catch { finalRes = parseErr(500, data); }
      } else if (name === "error") {
        finalRes = parseErr(500, data);
      } else if (options?.onEvent) {
        options.onEvent({ event: name, data });
      }
    };
    try {
      for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        buffer += decoder.decode(value, { stream: true });
        let nl = buffer.indexOf("\n");
        while (nl >= 0) {
          const line = buffer.slice(0, nl).replace(/\r$/, "");
          buffer = buffer.slice(nl + 1);
          if (line === "") {
            flush();
          } else if (line.startsWith("event:")) {
            evName = line.slice(6).trim() || "message";
          } else if (line.startsWith("data:")) {
            const raw = line.slice(5);
            dataLines.push(raw.startsWith(" ") ? raw.slice(1) : raw);
          }
          nl = buffer.indexOf("\n");
        }
      }
      flush();
    } catch (e) {
      const code = options?.signal?.aborted ? "request-aborted" : "network-error";
      return { ok: false, error: unexpected, code, status: 0, message: String(e) };
    }
    return finalRes ?? { ok: false, error: unexpected, code: "stream-ended", status: 0, message: "stream closed before completion" };
  }
"#;

pub fn generate(app: &App, list: &[Script]) -> String {
    let has_sse = list.iter().any(|s| s.spec.sse_action);
    let has_params = list.iter().any(|s| s.spec.path.iter().any(|g| matches!(g, Seg::Param(_))));
    let mut o = String::new();
    let w = &mut o;
    let _ = writeln!(w, "// Generated by `kumi client ts` from the specs of `{}`. Do not edit: change a spec.toml and run it again.", app.name);
    let _ = writeln!(w, "/* eslint-disable */");
    if has_sse {
        w.push_str(RUNTIME_SSE_TYPES);
    }
    if has_params {
        w.push_str(RUNTIME);
    } else {
        w.push_str(
            &RUNTIME.replace(
                "\n/** A value as one path segment. */\nfunction seg(v: string | number): string {\n  return encodeURIComponent(String(v));\n}\n",
                "\n",
            ),
        );
    }
    if has_sse {
        w.push_str(RUNTIME_SSE_METHOD);
    }
    // The functions sit in the class; the types follow it.
    for s in list {
        let t = &s.ty;
        let func = method_ident(&s.func);
        let has_input = !s.spec.input.is_empty();
        let arg = if has_input { format!("input: {t}Input") } else { String::new() };
        let call_arg = if has_input { format!("input: {t}Input, options?: CallOptions") } else { "options?: CallOptions".to_string() };
        let answers_file = s.spec.file_out.is_some();
        let result = if answers_file { format!("Result<FileAnswer, {t}Error>") } else { format!("Result<{t}Output, {t}Error>") };
        let in_num = input_num_spec(s);
        let out_num = output_num_spec(s);
        let path_ints: Vec<String> = if s.is_page() {
            s.spec
                .path
                .iter()
                .filter_map(|g| match g {
                    Seg::Param(name) => s.spec.input.iter().find(|f| &f.name == name && f.ty == Ty::Int).map(|f| {
                        let wire = f.wire_name();
                        format!("[{}, {}]", quote(wire, false), ts_access("input", wire))
                    }),
                    Seg::Lit(_) => None,
                })
                .collect()
        } else {
            Vec::new()
        };
        let path_ints_arg = if path_ints.is_empty() { None } else { Some(format!("[{}]", path_ints.join(", "))) };
        let in_expr = in_num.as_deref().unwrap_or("undefined");
        let out_expr = out_num.as_deref().unwrap_or("undefined");
        let tail = match path_ints_arg.as_deref() {
            Some(pi) => format!(", {answers_file}, {in_expr}, {out_expr}, options?.signal, {pi}"),
            None => format!(", {answers_file}, {in_expr}, {out_expr}, options?.signal"),
        };
        let _ = writeln!(w, "\n  /** {}{}{} */", s.headline(), if s.spec.doc.is_empty() { "" } else { " — " }, doc_line(&s.spec.doc));
        if s.is_page() {
            // A list travels as one pair per item.
            let query: Vec<String> = s
                .rest()
                .iter()
                .map(|f| {
                    let wire = f.wire_name();
                    let acc = ts_access("input", wire);
                    let qname = quote(wire, false);
                    match (f.list, f.ty) {
                        (true, Ty::Json) if f.optional => {
                            format!("...({acc} ?? []).map((v): [string, string] => [{qname}, typeof v === \"string\" ? v : JSON.stringify(v)])")
                        }
                        (true, Ty::Json) => {
                            format!("...{acc}.map((v): [string, string] => [{qname}, typeof v === \"string\" ? v : JSON.stringify(v)])")
                        }
                        (true, _) if f.optional => format!("...({acc} ?? []).map((v): [string, {}] => [{qname}, v])", ty(f.ty)),
                        (true, _) => format!("...{acc}.map((v): [string, {}] => [{qname}, v])", ty(f.ty)),
                        (false, Ty::Json) => {
                            format!(
                                "[{qname}, {acc} === undefined || {acc} === null ? undefined : typeof {acc} === \"string\" ? {acc} : JSON.stringify({acc})]"
                            )
                        }
                        (false, _) => format!("[{qname}, {acc}]"),
                    }
                })
                .collect();
            let query = format!("[{}]", query.join(", "));
            let _ = writeln!(w, "  {func}({call_arg}): Promise<{result}> {{");
            let _ = writeln!(w, "    return this.call({t}Errors, \"GET\", {}, {query}, undefined{tail});", path(s));
            let _ = writeln!(w, "  }}");
            if s.live {
                let _ = writeln!(
                    w,
                    "\n  /** `{func}`, kept up to date: `onChange` gets the output now and after every change. Returns the function that stops it. */"
                );
                let _ = writeln!(w, "  watch{t}({arg}{}onChange: (result: {result}) => void): () => void {{", if has_input { ", " } else { "" });
                let _ = writeln!(
                    w,
                    "    return this.watch({t}Errors, {}, {query}, () => this.{func}({}), onChange);",
                    path(s),
                    if has_input { "input" } else { "" }
                );
                let _ = writeln!(w, "  }}");
            }
            let out_ty = if answers_file { "FileAnswer".to_string() } else { format!("{t}Output") };
            let _ = writeln!(w, "\n  /** Reactive `LiveQuery` handle for `{func}` (use with `useKumiQuery` or `useSyncExternalStore`). */");
            let _ = writeln!(w, "  query{t}({arg}): LiveQuery<{out_ty}, {t}Error> {{");
            let _ = writeln!(
                w,
                "    return this.liveQuery({t}Errors, {}, {query}, {}, () => this.{func}({}));",
                path(s),
                if s.live { "true" } else { "false" },
                if has_input { "input" } else { "" }
            );
            let _ = writeln!(w, "  }}");
        } else if s.spec.sse_action {
            let sse_in_opts = match in_num.as_deref() {
                Some(i) => format!(", {i}"),
                None => String::new(),
            };
            let _ = writeln!(w, "  {func}({call_arg}): Promise<{result}> {{");
            let _ = writeln!(
                w,
                "    return this.streamAction({t}Errors, {}, {}, {}, options?.signal ? {{ signal: options.signal }} : undefined{sse_in_opts});",
                quote(&s.spec.method, false),
                path(s),
                if has_input { "input" } else { "{}" }
            );
            let _ = writeln!(w, "  }}");
            let _ = writeln!(w, "\n  /** Stream Server-Sent Events from `{func}` via `options.onEvent`, resolving with the final typed output. */");
            let _ = writeln!(w, "  stream{t}({arg}{}options?: SseStreamOptions): Promise<{result}> {{", if has_input { ", " } else { "" });
            let _ = writeln!(
                w,
                "    return this.streamAction({t}Errors, {}, {}, {}, options{sse_in_opts});",
                quote(&s.spec.method, false),
                path(s),
                if has_input { "input" } else { "{}" }
            );
            let _ = writeln!(w, "  }}");
        } else {
            let _ = writeln!(w, "  {func}({call_arg}): Promise<{result}> {{");
            let _ = writeln!(
                w,
                "    return this.call({t}Errors, {}, {}, [], {}{tail});",
                quote(&s.spec.method, false),
                path(s),
                if has_input { "input" } else { "{}" }
            );
            let _ = writeln!(w, "  }}");
        }
    }
    let _ = writeln!(w, "}}");
    if list.iter().any(|s| s.spec.input.iter().any(|f| f.ty == Ty::File)) {
        w.push_str(FILES);
    }
    for s in list {
        let t = &s.ty;
        let _ = writeln!(w, "\n// {}", s.headline());
        if !s.spec.input.is_empty() {
            let _ = writeln!(w, "export interface {t}Input {{");
            for f in &s.spec.input {
                let null = if f.nullable { " | null" } else { "" };
                let _ = writeln!(
                    w,
                    "  {}{}: {}{}{null};",
                    ts_prop(f.wire_name()),
                    if f.optional { "?" } else { "" },
                    field_ty(t, f),
                    if f.list { "[]" } else { "" }
                );
            }
            let _ = writeln!(w, "}}");
        }
        // The script's declared types: the objects its input and output hold.
        for def in &s.spec.types {
            let _ = writeln!(w, "export interface {} {{", crate::client::nested_ty(t, &def.name));
            for f in &def.fields {
                let (mark, null) = if f.optional { ("?", " | null") } else { ("", "") };
                let _ = writeln!(w, "  {}{mark}: {}{}{null};", ts_prop(f.wire_name()), field_ty(t, f), if f.list { "[]" } else { "" });
            }
            let _ = writeln!(w, "}}");
        }
        for (name, cols) in &s.rows {
            row(w, name, cols);
        }
        if s.spec.file_out.is_some() {
            let _ = writeln!(w, "/** The answer is a file: `FileAnswer`. */\nexport type {t}Output = FileAnswer;");
        } else {
            let _ = writeln!(w, "export interface {t}Output {{");
        }
        for f in &s.spec.output {
            let v = match &f.ty {
                OutTy::Scalar(x, opt) => format!("{}{}", ty(*x), if *opt { " | null" } else { "" }),
                OutTy::Row(q) => s.row_ty(q),
                OutTy::OptRow(q) => format!("{} | null", s.row_ty(q)),
                OutTy::Rows(q) => format!("{}[]", s.row_ty(q)),
                OutTy::List(x) => format!("{}[]", ty(*x)),
                OutTy::Obj(name, opt) => format!("{}{}", crate::client::nested_ty(t, name), if *opt { " | null" } else { "" }),
                OutTy::Objs(name) => format!("{}[]", crate::client::nested_ty(t, name)),
            };
            let _ = writeln!(w, "  {}: {v};", ts_prop(f.wire_name()));
        }
        if s.spec.file_out.is_none() {
            let _ = writeln!(w, "}}");
        }
        let codes: Vec<String> = s.errors.iter().map(|e| quote(e, false)).collect();
        let _ = writeln!(w, "export const {t}Errors = [{}] as const;", codes.join(", "));
        let _ = writeln!(w, "export type {t}Error = (typeof {t}Errors)[number];");
    }
    o
}

/// The type of one value of a field: a scalar's, or the name a declared type has here.
fn field_ty(script_ty: &str, f: &crate::spec::Field) -> String {
    match &f.obj {
        Some(name) => crate::client::nested_ty(script_ty, name),
        None => ty(f.ty).to_string(),
    }
}

fn collect_type_num_paths(types: &[crate::spec::TypeDef], type_name: &str, prefix: &str, floats: &mut Vec<String>, jsons: &mut Vec<String>) {
    let Some(def) = types.iter().find(|d| d.name == type_name) else { return };
    for f in &def.fields {
        let wire = f.wire_name();
        let base = if prefix.is_empty() { wire.to_string() } else { format!("{prefix}.{wire}") };
        collect_field_num_paths(types, f, &base, floats, jsons);
    }
}

fn collect_field_num_paths(types: &[crate::spec::TypeDef], f: &crate::spec::Field, base: &str, floats: &mut Vec<String>, jsons: &mut Vec<String>) {
    let path = if f.list { format!("{base}[]") } else { base.to_string() };
    if let Some(obj) = &f.obj {
        collect_type_num_paths(types, obj, &path, floats, jsons);
    } else if f.ty == Ty::Float {
        floats.push(path);
    } else if f.ty == Ty::Json {
        jsons.push(path);
    }
}

fn format_num_spec(floats: &[String], jsons: &[String]) -> Option<String> {
    if floats.is_empty() && jsons.is_empty() {
        return None;
    }
    let mut parts = Vec::new();
    if !floats.is_empty() {
        let items: Vec<String> = floats.iter().map(|p| quote(p, false)).collect();
        parts.push(format!("f: [{}]", items.join(", ")));
    }
    if !jsons.is_empty() {
        let items: Vec<String> = jsons.iter().map(|p| quote(p, false)).collect();
        parts.push(format!("j: [{}]", items.join(", ")));
    }
    Some(format!("{{ {} }}", parts.join(", ")))
}

fn input_num_spec(s: &Script) -> Option<String> {
    let mut floats = Vec::new();
    let mut jsons = Vec::new();
    for f in &s.spec.input {
        collect_field_num_paths(&s.spec.types, f, f.wire_name(), &mut floats, &mut jsons);
    }
    format_num_spec(&floats, &jsons)
}

fn output_num_spec(s: &Script) -> Option<String> {
    if s.spec.file_out.is_some() {
        return None;
    }
    let mut floats = Vec::new();
    let mut jsons = Vec::new();
    for f in &s.spec.output {
        let wire = f.wire_name();
        match &f.ty {
            OutTy::Scalar(Ty::Float, _) => floats.push(wire.to_string()),
            OutTy::Scalar(Ty::Json, _) => jsons.push(wire.to_string()),
            OutTy::List(Ty::Float) => floats.push(format!("{wire}[]")),
            OutTy::List(Ty::Json) => jsons.push(format!("{wire}[]")),
            OutTy::Row(q) | OutTy::OptRow(q) => {
                let rty = s.row_ty(q);
                if let Some((_, cols)) = s.rows.iter().find(|(n, _)| *n == rty) {
                    for c in *cols {
                        if c.ty == Ty::Float {
                            floats.push(format!("{wire}.{}", c.name));
                        } else if c.ty == Ty::Json {
                            jsons.push(format!("{wire}.{}", c.name));
                        }
                    }
                }
            }
            OutTy::Rows(q) => {
                let rty = s.row_ty(q);
                if let Some((_, cols)) = s.rows.iter().find(|(n, _)| *n == rty) {
                    for c in *cols {
                        if c.ty == Ty::Float {
                            floats.push(format!("{wire}[].{}", c.name));
                        } else if c.ty == Ty::Json {
                            jsons.push(format!("{wire}[].{}", c.name));
                        }
                    }
                }
            }
            OutTy::Obj(name, _) => collect_type_num_paths(&s.spec.types, name, wire, &mut floats, &mut jsons),
            OutTy::Objs(name) => collect_type_num_paths(&s.spec.types, name, &format!("{wire}[]"), &mut floats, &mut jsons),
            _ => {}
        }
    }
    format_num_spec(&floats, &jsons)
}
