//! The Swift client: `URLSession` and `Codable`. No package.
use super::{Script, doc_line, lower_camel, quote, scalar};
use crate::spec::{App, Col, OutTy, Seg, Ty};
use std::fmt::Write as _;

const RUNTIME: &str = r##"import Foundation
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif

/// What is known about a call that failed. `code` is the error as the server named it;
/// "network-error" when the server could not be reached (`status` 0), "decode-error" when its
/// answer could not be read, "http-<status>" when it named nothing. A code with a hyphen is
/// never a declared error.
/// A file as a call sends it: inside the JSON body, as base64. That fits small files: the
/// whole body is bound by the server's limit for a body (a megabyte unless it was raised).
/// For a larger one post a form (`multipart/form-data`) to the same address.
public struct KumiFile: Codable, Hashable, Sendable {
    public var name: String
    /// The content type, as far as the sender knows it. The server goes by the bytes where they say.
    public var type: String?
    public var base64: String

    public init(name: String, type: String? = nil, data: Data) {
        self.name = name
        self.type = type
        self.base64 = data.base64EncodedString()
    }
}

/// What a call to a script that answers a file returns: the bytes, with the name and the
/// content type the server sent them under.
public struct KumiFileAnswer: Hashable, Sendable {
    public var name: String
    public var type: String
    public var data: Data
}

public struct KumiFailure: Error, Equatable, Sendable {
    public let code: String
    public let status: Int
    public let message: String
    public let detail: String?

    public init(code: String, status: Int, message: String, detail: String? = nil) {
        self.code = code
        self.status = status
        self.message = message
        self.detail = detail
    }
}

/// The errors of one script: one case per declared error, the built-in ones, and a catch-all.
public protocol KumiError: Error, Equatable, Sendable {
    init(_ failure: KumiFailure)
    var failure: KumiFailure { get }
}

public final class KumiClient: @unchecked Sendable {
    /// Where the app is, without a trailing slash: "https://app.example.com".
    public let baseURL: String
    private let urlSession: URLSession
    private let lock = NSLock()
    private var heldApiKey: String?
    private var held: String?
    private var listener: (@Sendable (String?) -> Void)?
    private var tokenProvider: (@Sendable () async -> String?)?

    /// `session` is what `onSession` handed out earlier. `onSession` is called when a call
    /// signed the caller in (the session cookie's value) or out (nil): keep the value in the
    /// Keychain and pass it to the next client.
    ///
    /// `apiKey` is an API key to call with in place of a session, in an app that takes them:
    /// it is sent as `Authorization: Bearer <key>` with every call. `getToken` supplies a
    /// fresh bearer token (such as a short-lived JWT) on every call and live reconnect,
    /// retrying once on 401 when refreshed.
    public init(
        baseURL: String,
        session: String? = nil,
        onSession: (@Sendable (String?) -> Void)? = nil,
        apiKey: String? = nil,
        getToken: (@Sendable () async -> String?)? = nil
    ) {
        self.heldApiKey = (apiKey?.isEmpty == false) ? apiKey : nil
        self.tokenProvider = getToken
        var base = baseURL
        while base.hasSuffix("/") {
            base.removeLast()
        }
        self.baseURL = base
        self.held = session
        self.listener = onSession
        // The client holds the cookie itself, so that it is one value the app can store and
        // share with a web view. URLSession's own cookie handling is off.
        let c = URLSessionConfiguration.ephemeral
        c.httpShouldSetCookies = false
        c.httpCookieAcceptPolicy = .never
        c.httpCookieStorage = nil
        c.urlCache = nil
        c.requestCachePolicy = .reloadIgnoringLocalCacheData
        self.urlSession = URLSession(configuration: c)
    }

    /// The session cookie's value, or nil when nobody is signed in. Setting it does not call `onSession`.
    public var session: String? {
        get {
            lock.lock()
            defer { lock.unlock() }
            return held
        }
        set {
            lock.lock()
            held = newValue
            lock.unlock()
        }
    }

    /// The bearer token / API key sent with calls when `getToken` is not set.
    public var apiKey: String? {
        get {
            lock.lock()
            defer { lock.unlock() }
            return heldApiKey
        }
        set {
            lock.lock()
            heldApiKey = (newValue?.isEmpty == false) ? newValue : nil
            lock.unlock()
        }
    }

    /// Update the static bearer token.
    public func setToken(_ token: String?) {
        self.apiKey = token
    }

    /// Replace (or clear) the async bearer token provider.
    public func setTokenProvider(_ getToken: (@Sendable () async -> String?)?) {
        lock.lock()
        self.tokenProvider = getToken
        lock.unlock()
    }

    /// Replace the function that is told about sign-ins and sign-outs.
    public func onSession(_ listener: (@Sendable (String?) -> Void)?) {
        lock.lock()
        self.listener = listener
        lock.unlock()
    }

    /// Resolve a relative Kumi file URL (e.g. `/_kumi/files/...`) against `baseURL`; absolute `http(s)://` URLs pass through unchanged.
    /// Rejects protocol-relative URLs (`//...`), non-http(s) schemes (`javascript:`, `data:`), and path traversal segments (`..`, `%2e%2e`, `%2f`).
    public func fileURL(_ path: String) -> String {
        if path.isEmpty {
            return ""
        }
        let lower = path.lowercased()
        if lower.hasPrefix("http://") || lower.hasPrefix("https://") {
            return path
        }
        if path.hasPrefix("//") {
            return ""
        }
        if let colon = path.firstIndex(of: ":") {
            let scheme = path[..<colon]
            if !scheme.isEmpty && !scheme.contains("/") && !scheme.contains("?") && !scheme.contains("#") {
                return ""
            }
        }
        let rel = path.hasPrefix("/") ? path : "/" + path
        let pathOnly = String(rel.prefix { $0 != "?" && $0 != "#" })
        if Self.strays(pathOnly) {
            return ""
        }
        return baseURL.isEmpty ? rel : baseURL + rel
    }

    private static let urlAllowed = CharacterSet(charactersIn: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~")

    /// A value as one path segment or one query value (RFC 3986 ASCII unreserved only, so
    /// UTF-8 characters like æ/ø/å and emoji are always percent-encoded).
    static func enc(_ text: String) -> String {
        text.addingPercentEncoding(withAllowedCharacters: urlAllowed) ?? ""
    }

    /// True for a single encoded path segment that would stray across routes or proxies:
    /// empty, ".", "..", a slash or backslash, a control character, or percent-encoded traversal
    /// (including double-encoded "%2e%2e" or "%2f").
    static func badSegment(_ raw: Substring) -> Bool {
        if raw.isEmpty || raw == "." || raw == ".." {
            return true
        }
        guard let decoded = String(raw).removingPercentEncoding else {
            return true
        }
        if decoded.isEmpty || decoded == "." || decoded == ".." {
            return true
        }
        for b in decoded.utf8 {
            if b < 0x20 || b == 0x7f || b == 0x2f || b == 0x5c {
                return true
            }
        }
        let lower = decoded.lowercased()
        if lower.contains("%2f") || lower.contains("%5c") || lower.contains("%7f") {
            return true
        }
        if lower.contains("%0") || lower.contains("%1") {
            let bytes = Array(lower.utf8)
            for i in 0..<bytes.count where bytes[i] == 0x25 && i + 2 < bytes.count {
                let hi = bytes[i + 1]
                let lo = bytes[i + 2]
                let isHex = (lo >= 0x30 && lo <= 0x39) || (lo >= 0x61 && lo <= 0x66)
                if (hi == 0x30 || hi == 0x31) && isHex {
                    return true
                }
            }
        }
        let dots = lower.replacingOccurrences(of: "%2e", with: ".")
        return dots == "." || dots == ".."
    }

    /// True for a path that would not be sent as written: an empty segment, ".", "..",
    /// a slash, backslash, control character, or percent-encoded traversal.
    /// Such a call is answered here, as "invalid", and never sent.
    static func strays(_ path: String) -> Bool {
        path != "/" && path.split(separator: "/", omittingEmptySubsequences: false).dropFirst().contains { badSegment($0) }
    }

    /// A page that answers this is not going to accept this caller on the next try either.
    static func refuses(_ status: Int) -> Bool {
        status >= 400 && status < 500 && status != 408 && status != 429
    }

    /// A path with its query string: what follows the server's address.
    static func target(_ path: String, _ query: [(String, String?)]) -> String {
        var text = path
        var first = true
        for (key, value) in query {
            guard let value else { continue }
            text += (first ? "?" : "&") + enc(key) + "=" + enc(value)
            first = false
        }
        return text
    }

    private func tokenSource() -> ((@Sendable () async -> String?)?, String?) {
        lock.lock()
        defer { lock.unlock() }
        return (tokenProvider, heldApiKey)
    }

    private func resolveToken() async -> String? {
        let (provider, fallback) = tokenSource()
        if let provider {
            let tok = await provider()
            return (tok?.isEmpty == false) ? tok : nil
        }
        return (fallback?.isEmpty == false) ? fallback : nil
    }

    private func hasTokenProvider() -> Bool {
        lock.lock()
        defer { lock.unlock() }
        return tokenProvider != nil
    }

    private func request(_ method: String, _ path: String, _ query: [(String, String?)], _ body: Data?, _ accept: String, _ token: String?) -> URLRequest? {
        guard let url = URL(string: baseURL + Self.target(path, query)) else { return nil }
        var r = URLRequest(url: url)
        r.httpMethod = method
        r.setValue(accept, forHTTPHeaderField: "Accept")
        if let body {
            r.httpBody = body
            r.setValue("application/json", forHTTPHeaderField: "Content-Type")
        }
        if let token, !token.isEmpty {
            r.setValue("Bearer " + token, forHTTPHeaderField: "Authorization")
        }
        if let session {
            // Under both names of the cookie: a server in production reads the `__Host-` one, one in development the plain one.
            r.setValue("__Host-kumi_session=" + session + "; kumi_session=" + session, forHTTPHeaderField: "Cookie")
        }
        return r
    }

    private static func cookieValue(_ header: String, name: String) -> String? {
        let needle = name + "="
        var start = header.startIndex
        while let range = header.range(of: needle, range: start..<header.endIndex) {
            let atBoundary: Bool
            if range.lowerBound == header.startIndex {
                atBoundary = true
            } else {
                let prev = header[header.index(before: range.lowerBound)]
                atBoundary = prev == "," || prev == " " || prev == "\t"
            }
            if atBoundary {
                return String(header[range.upperBound...].prefix { $0 != ";" && $0 != "," })
            }
            start = range.upperBound
        }
        return nil
    }

    /// Take a sign-in or sign-out from a response.
    private func note(_ http: HTTPURLResponse) {
        // Prefer `__Host-kumi_session` over plain `kumi_session`: a server in production sets `__Host-` and ends the plain one in the same answer.
        guard let set = http.value(forHTTPHeaderField: "Set-Cookie") else { return }
        guard let value = Self.cookieValue(set, name: "__Host-kumi_session") ?? Self.cookieValue(set, name: "kumi_session") else { return }
        let next: String? = value.isEmpty ? nil : value
        lock.lock()
        let changed = next != held
        held = next
        let tell = listener
        lock.unlock()
        if changed {
            tell?(next)
        }
    }

    private func rawSend(_ method: String, _ path: String, _ query: [(String, String?)], _ body: Data?, _ accept: String) async throws(KumiFailure) -> (Data, HTTPURLResponse) {
        let firstToken = await resolveToken()
        let attempt: @Sendable (String?) async throws(KumiFailure) -> (Data, HTTPURLResponse) = { tok throws(KumiFailure) in
            guard let req = self.request(method, path, query, body, accept, tok) else {
                throw KumiFailure(code: "network-error", status: 0, message: "not a URL: \(self.baseURL)\(path)")
            }
            let data: Data
            let response: URLResponse
            do {
                (data, response) = try await self.urlSession.data(for: req)
            } catch {
                throw KumiFailure(code: "network-error", status: 0, message: error.localizedDescription)
            }
            guard let http = response as? HTTPURLResponse else {
                throw KumiFailure(code: "network-error", status: 0, message: "not an HTTP response")
            }
            return (data, http)
        }
        var (data, http) = try await attempt(firstToken)
        if http.statusCode == 401 && hasTokenProvider() {
            let refreshed = await resolveToken()
            if let refreshed, refreshed != firstToken {
                (data, http) = try await attempt(refreshed)
            }
        }
        note(http)
        return (data, http)
    }

    private func send(_ method: String, _ path: String, _ query: [(String, String?)], _ body: Data?) async throws(KumiFailure) -> (Data, Int) {
        let (data, http) = try await rawSend(method, path, query, body, "application/json")
        return (data, http.statusCode)
    }

    private struct Wire: Decodable {
        let error: String?
        let message: String?
        let detail: String?
    }

    private func call<T: Decodable>(_ method: String, _ path: String, _ query: [(String, String?)], _ body: Data?) async throws(KumiFailure) -> T {
        if Self.strays(path) {
            throw KumiFailure(code: "invalid", status: 0, message: "a path parameter is empty, \".\" or \"..\": nothing was sent")
        }
        let (data, status) = try await send(method, path, query, body)
        if (200..<300).contains(status) {
            let payload = (status == 204 && data.isEmpty) ? Data("{}".utf8) : data
            do {
                return try JSONDecoder().decode(T.self, from: payload)
            } catch {
                throw KumiFailure(code: "decode-error", status: status, message: "\(error)")
            }
        }
        let wire = try? JSONDecoder().decode(Wire.self, from: data)
        throw KumiFailure(
            code: wire?.error ?? "http-\(status)",
            status: status,
            message: wire?.message ?? String(decoding: data.prefix(200), as: UTF8.self),
            detail: wire?.detail
        )
    }

    /// A call to a script that answers a file: its bytes, and what the headers say it is.
    private func file(_ method: String, _ path: String, _ query: [(String, String?)], _ body: Data?) async throws(KumiFailure) -> KumiFileAnswer {
        if Self.strays(path) {
            throw KumiFailure(code: "invalid", status: 0, message: "a path parameter is empty, \".\" or \"..\": nothing was sent")
        }
        let (data, http) = try await rawSend(method, path, query, body, "application/json")
        if (200..<300).contains(http.statusCode) {
            let type = (http.value(forHTTPHeaderField: "Content-Type") ?? "").split(separator: ";").first.map { $0.trimmingCharacters(in: .whitespaces) } ?? ""
            return KumiFileAnswer(name: Self.fileName(http.value(forHTTPHeaderField: "Content-Disposition") ?? ""), type: type, data: data)
        }
        let wire = try? JSONDecoder().decode(Wire.self, from: data)
        throw KumiFailure(
            code: wire?.error ?? "http-\(http.statusCode)",
            status: http.statusCode,
            message: wire?.message ?? String(decoding: data.prefix(200), as: UTF8.self),
            detail: wire?.detail
        )
    }

    /// The name in a `Content-Disposition` header: the encoded form when there is one.
    static func fileName(_ disposition: String) -> String {
        if let at = disposition.range(of: "filename*=utf-8''", options: .caseInsensitive) {
            let raw = String(disposition[at.upperBound...].prefix { $0 != ";" })
            if let name = raw.removingPercentEncoding {
                return name
            }
        }
        if let at = disposition.range(of: "filename=\"", options: .caseInsensitive) {
            return String(disposition[at.upperBound...].prefix { $0 != "\"" })
        }
        return "file"
    }

    private func json<T: Encodable>(_ input: T) throws(KumiFailure) -> Data {
        do {
            return try JSONEncoder().encode(input)
        } catch {
            throw KumiFailure(code: "invalid", status: 0, message: "cannot encode input as JSON: \(error)")
        }
    }

    /// Fetch a watched page and hand it on when it differs from the last one. False when the
    /// page refuses this caller, which ends the subscription.
    private static func deliver<T: Equatable & Sendable, E: KumiError>(
        _ get: @Sendable () async -> Result<T, E>,
        _ last: inout Result<T, E>?,
        _ out: AsyncStream<Result<T, E>>.Continuation
    ) async -> Bool {
        let result = await get()
        if Task.isCancelled {
            return false
        }
        if result != last {
            last = result
            out.yield(result)
        }
        if case .failure(let e) = result, refuses(e.failure.status) {
            return false
        }
        return true
    }

    /// Keep a live page's output up to date. The page is fetched when the stream is asked for,
    /// at the stream's first sign of life, and after every push; each result that differs from
    /// the one before is yielded. A stream that
    /// ends is opened again. A page that refuses the caller is yielded once, as the error of an
    /// ordinary call, and the sequence finishes. Stop by ending the loop that reads it or by
    /// cancelling its task.
    private func watch<T: Equatable & Sendable, E: KumiError>(
        _ path: String,
        _ query: [(String, String?)],
        _ get: @escaping @Sendable () async -> Result<T, E>
    ) -> AsyncStream<Result<T, E>> {
        AsyncStream { continuation in
            let task = Task {
                var last: Result<T, E>? = nil
                // Nothing to subscribe to: the typed call says why, without sending anything.
                if Self.strays(path) {
                    _ = await Self.deliver(get, &last, continuation)
                    continuation.finish()
                    return
                }
                var backoff: UInt64 = 1000
                var alive = true
                while alive && !Task.isCancelled {
                    var wait = backoff
                    let token = await self.resolveToken()
                    if let request = self.request("GET", path, query, nil, "text/event-stream, application/json", token) {
                        do {
                            // URLSession reports a response only with its first byte, which is
                            // the stream's first line (`: open`, sent once it is subscribed). So
                            // the page is fetched as soon as the request for the stream is under
                            // way, and once more at that line: whatever changed before the
                            // stream was subscribed is in the second fetch, and whatever changes
                            // after it arrives as a push (`event: patch` or `event: html`).
                            async let opening = self.urlSession.bytes(for: request)
                            alive = await Self.deliver(get, &last, continuation)
                            if !alive {
                                break
                            }
                            let (bytes, response) = try await opening
                            let http = response as? HTTPURLResponse
                            if let http {
                                self.note(http)
                            }
                            let status = http?.statusCode ?? 0
                            if status == 200 && (http?.value(forHTTPHeaderField: "Content-Type") ?? "").contains("text/event-stream") {
                                backoff = 1000
                                wait = 1000
                                var line: [UInt8] = []
                                var pushed = false
                                var confirmed = false
                                for try await byte in bytes {
                                    if byte != 10 {
                                        // Only the start of a line matters: what a push carries is fetched as data.
                                        if line.count < 64 {
                                            line.append(byte)
                                        }
                                        continue
                                    }
                                    if line.last == 13 {
                                        line.removeLast()
                                    }
                                    let text = String(decoding: line, as: UTF8.self)
                                    line.removeAll(keepingCapacity: true)
                                    if text.isEmpty {
                                        if pushed {
                                            pushed = false
                                            alive = await Self.deliver(get, &last, continuation)
                                            if !alive {
                                                break
                                            }
                                        }
                                        continue
                                    }
                                    if !confirmed {
                                        confirmed = true
                                        pushed = true
                                    }
                                    if text.hasPrefix("event:") {
                                        if ["html", "patch"].contains(text.dropFirst(6).trimmingCharacters(in: .whitespaces)) {
                                            pushed = true
                                        }
                                    } else if text.hasPrefix("retry:"), let ms = UInt64(text.dropFirst(6).trimmingCharacters(in: .whitespaces)), ms > 0 {
                                        wait = ms
                                    }
                                }
                            } else {
                                // Refused. The typed call says why.
                                if Self.refuses(status) {
                                    alive = await Self.deliver(get, &last, continuation)
                                }
                                backoff = min(backoff * 2, 60000)
                                wait = backoff
                            }
                        } catch {
                            backoff = min(backoff * 2, 60000)
                            wait = backoff
                        }
                    }
                    if alive && !Task.isCancelled {
                        try? await Task.sleep(nanoseconds: wait * 1_000_000)
                    }
                }
                continuation.finish()
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }
"##;

const KEYWORDS: &[&str] = &[
    "associatedtype",
    "class",
    "deinit",
    "enum",
    "extension",
    "fileprivate",
    "func",
    "import",
    "init",
    "inout",
    "internal",
    "let",
    "open",
    "operator",
    "private",
    "precedencegroup",
    "protocol",
    "public",
    "rethrows",
    "static",
    "struct",
    "subscript",
    "typealias",
    "var",
    "break",
    "case",
    "catch",
    "continue",
    "default",
    "defer",
    "do",
    "else",
    "fallthrough",
    "for",
    "guard",
    "if",
    "in",
    "repeat",
    "return",
    "throw",
    "switch",
    "where",
    "while",
    "as",
    "await",
    "false",
    "is",
    "nil",
    "self",
    "super",
    "throws",
    "true",
    "try",
];

const CLIENT_MEMBERS: &[&str] = &[
    "baseURL",
    "urlSession",
    "lock",
    "heldApiKey",
    "held",
    "listener",
    "tokenProvider",
    "session",
    "apiKey",
    "setToken",
    "setTokenProvider",
    "onSession",
    "fileURL",
    "urlAllowed",
    "enc",
    "badSegment",
    "strays",
    "refuses",
    "target",
    "tokenSource",
    "resolveToken",
    "hasTokenProvider",
    "request",
    "cookieValue",
    "note",
    "rawSend",
    "send",
    "call",
    "file",
    "fileName",
    "json",
    "deliver",
    "watch",
];

/// A method name on `KumiClient` that neither is a keyword nor collides with `KumiClient` members.
fn method_ident(name: &str) -> String {
    if CLIENT_MEMBERS.contains(&name) { format!("{name}_") } else { ident(name) }
}

/// A name as Swift accepts it.
pub fn ident(name: &str) -> String {
    if KEYWORDS.contains(&name) { format!("`{name}`") } else { name.to_string() }
}

/// An error code as an enum case: `not_a_draft` → `notADraft`.
pub fn case(code: &str) -> String {
    match code.strip_suffix('_') {
        Some(base) => format!("{}_", lower_camel(base)),
        None => ident(&lower_camel(code)),
    }
}

pub fn ty(t: Ty) -> &'static str {
    scalar(t, "Int", "Double", "String", "Bool", "String")
}

fn structure(w: &mut String, name: &str, fields: &[(String, String, String, bool)]) {
    let _ = writeln!(w, "public struct {name}: Codable, Hashable, Sendable {{");
    for (n, _, t, _) in fields {
        let _ = writeln!(w, "    public var {}: {t}", ident(n));
    }
    if fields.iter().any(|(n, wire, _, _)| n != wire) {
        let _ = writeln!(w, "\n    private enum CodingKeys: String, CodingKey {{");
        for (n, wire, _, _) in fields {
            if n == wire {
                let _ = writeln!(w, "        case {}", ident(n));
            } else {
                let _ = writeln!(w, "        case {} = {}", ident(n), quote(wire, false));
            }
        }
        let _ = writeln!(w, "    }}");
    }
    let args: Vec<String> = fields.iter().map(|(n, _, t, opt)| format!("{}: {t}{}", ident(n), if *opt { " = nil" } else { "" })).collect();
    let _ = writeln!(w, "{}    public init({}) {{", if fields.is_empty() { "" } else { "\n" }, args.join(", "));
    for (n, _, _, _) in fields {
        let _ = writeln!(w, "        self.{0} = {0}", ident(n));
    }
    let _ = writeln!(w, "    }}\n}}");
}

fn row(w: &mut String, name: &str, cols: &[Col]) {
    let fields: Vec<(String, String, String, bool)> =
        cols.iter().map(|c| (c.name.clone(), c.name.clone(), format!("{}{}", ty(c.ty), if c.nullable { "?" } else { "" }), c.nullable)).collect();
    structure(w, name, &fields);
}

/// The path as a string literal with `input` interpolated.
pub fn path(s: &Script) -> String {
    let mut p = String::from("\"");
    for g in &s.spec.path {
        match g {
            Seg::Lit(l) => {
                p.push('/');
                p.push_str(&l.replace('\\', "\\\\").replace('"', "\\\""));
            }
            Seg::Param(name) => {
                let text = s.spec.input.iter().any(|f| &f.name == name && f.ty != Ty::Int);
                let _ = match text {
                    true => write!(p, "/\\(KumiClient.enc(input.{}))", ident(name)),
                    false => write!(p, "/\\(input.{})", ident(name)),
                };
            }
        }
    }
    if s.spec.path.is_empty() {
        p.push('/');
    }
    p.push('"');
    p
}

/// The fields that travel in the query string, as `[(String, String?)]`.
pub fn query(s: &Script) -> String {
    let items: Vec<String> = s
        .rest()
        .iter()
        .filter(|f| !f.list)
        .map(|f| {
            let v = format!("input.{}", ident(&f.name));
            let text = match (f.ty, f.optional) {
                (Ty::Text | Ty::Date | Ty::DateTime | Ty::Uuid | Ty::Json, _) => v,
                (Ty::Int | Ty::Float, false) => format!("String({v})"),
                (Ty::Int | Ty::Float, true) => format!("{v}.map {{ String($0) }}"),
                (Ty::Bool, false) => format!("{v} ? \"true\" : \"false\""),
                (Ty::Bool, true) => format!("{v}.map {{ $0 ? \"true\" : \"false\" }}"),
                // A file is no part of an address, and neither is a nested value.
                (Ty::File | Ty::Nested, _) => "nil".to_string(),
            };
            format!("({}, {text})", quote(f.wire_name(), false))
        })
        .collect();
    // A list travels as one pair per item.
    let lists: String = s
        .rest()
        .iter()
        .filter(|f| f.list)
        .map(|f| {
            let item = if matches!(f.ty, Ty::Int | Ty::Float | Ty::Bool) { "String($0)" } else { "$0" };
            let input = format!("input.{}", ident(&f.name));
            let list = if f.optional { format!("({input} ?? [])") } else { input };
            format!(" + {list}.map {{ ({}, Optional({item})) }}", quote(f.wire_name(), false))
        })
        .collect();
    if items.is_empty() && !lists.is_empty() { format!("[(String, String?)](){lists}") } else { format!("[{}]{lists}", items.join(", ")) }
}

pub fn generate(app: &App, list: &[Script]) -> String {
    let mut o = String::new();
    let w = &mut o;
    let _ = writeln!(w, "// Generated by `kumi client swift` from the specs of `{}`. Do not edit: change a spec.toml and run it again.", app.name);
    w.push_str(RUNTIME);
    for s in list {
        let t = &s.ty;
        let func = method_ident(&s.func);
        let has_input = !s.spec.input.is_empty();
        let arg = if has_input { format!("_ input: {t}Input") } else { String::new() };
        let _ = writeln!(w, "\n    /// {}{}{}", s.headline(), if s.spec.doc.is_empty() { "" } else { " — " }, doc_line(&s.spec.doc));
        // A script that answers a file returns its bytes, with the name and type.
        let (out, call) = if s.spec.file_out.is_some() { ("KumiFileAnswer".to_string(), "file") } else { (format!("{t}Output"), "call") };
        let _ = writeln!(w, "    public func {func}({arg}) async throws({t}Error) -> {out} {{");
        let _ = writeln!(w, "        do {{");
        if s.is_page() {
            let _ = writeln!(w, "            return try await {call}(\"GET\", {}, {}, nil)", path(s), query(s));
        } else {
            let body = if has_input { "try json(input)" } else { "Data(\"{}\".utf8)" };
            let _ = writeln!(w, "            return try await {call}({}, {}, [], {body})", quote(&s.spec.method, false), path(s));
        }
        let _ = writeln!(w, "        }} catch {{\n            throw {t}Error(error)\n        }}\n    }}");
        if s.live {
            let _ = writeln!(w, "\n    /// `{func}`, kept up to date: the output now and after every change, until the loop that reads it ends.");
            let _ = writeln!(w, "    public func watch{t}({arg}) -> AsyncStream<Result<{t}Output, {t}Error>> {{");
            let _ = writeln!(w, "        watch({}, {}) {{ () async -> Result<{t}Output, {t}Error> in", path(s), query(s));
            let _ = writeln!(
                w,
                "            do throws({t}Error) {{\n                return .success(try await self.{func}({}))\n            }} catch {{\n                return .failure(error)\n            }}\n        }}\n    }}",
                if has_input { "input" } else { "" }
            );
        }
    }
    let _ = writeln!(w, "}}");
    for s in list {
        let t = &s.ty;
        let _ = writeln!(w, "\n// {}", s.headline());
        if !s.spec.input.is_empty() {
            let fields: Vec<(String, String, String, bool)> = s
                .spec
                .input
                .iter()
                .map(|f| {
                    (
                        f.name.clone(),
                        f.wire_name().to_string(),
                        if f.list {
                            format!("[{}]{}", field_ty(t, f), if f.optional { "?" } else { "" })
                        } else {
                            format!("{}{}", field_ty(t, f), if f.optional { "?" } else { "" })
                        },
                        f.optional,
                    )
                })
                .collect();
            structure(w, &format!("{t}Input"), &fields);
        }
        // The script's declared types: the objects its input and output hold.
        for def in &s.spec.types {
            let fields: Vec<(String, String, String, bool)> = def
                .fields
                .iter()
                .map(|f| {
                    (
                        f.name.clone(),
                        f.wire_name().to_string(),
                        if f.list { format!("[{}]", field_ty(t, f)) } else { format!("{}{}", field_ty(t, f), if f.optional { "?" } else { "" }) },
                        f.optional,
                    )
                })
                .collect();
            structure(w, &crate::client::nested_ty(t, &def.name), &fields);
        }
        for (name, cols) in &s.rows {
            row(w, name, cols);
        }
        let fields: Vec<(String, String, String, bool)> = s
            .spec
            .output
            .iter()
            .map(|f| {
                let wire = f.wire_name().to_string();
                match &f.ty {
                    OutTy::Scalar(x, opt) => (f.name.clone(), wire, format!("{}{}", ty(*x), if *opt { "?" } else { "" }), *opt),
                    OutTy::Row(q) => (f.name.clone(), wire, s.row_ty(q), false),
                    OutTy::OptRow(q) => (f.name.clone(), wire, format!("{}?", s.row_ty(q)), true),
                    OutTy::Rows(q) => (f.name.clone(), wire, format!("[{}]", s.row_ty(q)), false),
                    OutTy::List(x) => (f.name.clone(), wire, format!("[{}]", ty(*x)), false),
                    OutTy::Obj(name, opt) => (f.name.clone(), wire, format!("{}{}", crate::client::nested_ty(t, name), if *opt { "?" } else { "" }), *opt),
                    OutTy::Objs(name) => (f.name.clone(), wire, format!("[{}]", crate::client::nested_ty(t, name)), false),
                }
            })
            .collect();
        if s.spec.file_out.is_none() {
            structure(w, &format!("{t}Output"), &fields);
        }
        let _ = writeln!(w, "public enum {t}Error: KumiError {{");
        for e in &s.errors {
            let _ = writeln!(w, "    case {}(KumiFailure)", case(e));
        }
        let _ = writeln!(w, "\n    public init(_ failure: KumiFailure) {{\n        switch failure.code {{");
        for e in s.errors.iter().filter(|e| **e != s.catch_all) {
            let _ = writeln!(w, "        case {}: self = .{}(failure)", quote(e, false), case(e));
        }
        let _ = writeln!(w, "        default: self = .{}(failure)\n        }}\n    }}", case(&s.catch_all));
        let cases: Vec<String> = s.errors.iter().map(|e| format!(".{}(let f)", case(e))).collect();
        let _ = writeln!(
            w,
            "\n    public var failure: KumiFailure {{\n        switch self {{\n        case {}: return f\n        }}\n    }}\n}}",
            cases.join(", ")
        );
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
