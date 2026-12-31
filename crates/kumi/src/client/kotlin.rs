//! The Kotlin client: `HttpURLConnection` and a JSON reader of its own, so that the one file
//! runs on Android and on any JVM with nothing but the Kotlin standard library.
use super::{Script, doc_line, quote, scalar};
use crate::spec::{App, Col, OutTy, Seg, Ty};
use std::fmt::Write as _;

const RUNTIME: &str = r#"
import java.net.HttpURLConnection
import java.net.URI
import java.net.URLEncoder
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference

/**
 * What is known about a call that failed. `code` is the error as the server named it;
 * "network-error" when the server could not be reached (`status` 0), "decode-error" when its
 * answer could not be read, "http-<status>" when it named nothing. A code with a hyphen is
 * never a declared error.
 */
data class KumiFailure(val code: String, val status: Int, val message: String, val detail: String? = null)

/**
 * What a call to a script that answers a file returns: the bytes, with the name and the
 * content type the server sent them under.
 */
class KumiFileAnswer(val name: String, val type: String, val bytes: ByteArray)

/** A value of a type a script declares: it writes itself as JSON. */
interface KumiNested {
    fun toJson(): String
}

/**
 * A file as a call sends it: inside the JSON body, as base64. That fits small files: the
 * whole body is bound by the server's limit for a body (a megabyte unless it was raised).
 * For a larger one post a form (`multipart/form-data`) to the same address.
 */
data class KumiFile(val name: String, val type: String?, val base64: String) {
    constructor(name: String, type: String?, bytes: ByteArray) : this(name, type, java.util.Base64.getEncoder().encodeToString(bytes))
}

/** How a call ended: with the script's output, or with one of its errors and what the server said. */
sealed class KumiResult<out T, out E> {
    data class Ok<out T>(val value: T) : KumiResult<T, Nothing>()
    data class Failed<out E>(val error: E, val failure: KumiFailure) : KumiResult<Nothing, E>()
}

/** A JSON value, read without a library. */
internal class Json(private val value: Any?) {
    private fun field(name: String): Any? = (value as? Map<*, *>)?.get(name)

    private fun missing(name: String, what: String): Nothing = throw IllegalStateException("`$name` is not $what")

    fun long(name: String): Long = longOrNull(name) ?: missing(name, "a whole number")
    fun longOrNull(name: String): Long? = field(name) as? Long
    fun double(name: String): Double = doubleOrNull(name) ?: missing(name, "a number")
    fun doubleOrNull(name: String): Double? = (field(name) as? Number)?.toDouble()
    fun text(name: String): String = textOrNull(name) ?: missing(name, "text")
    fun textOrNull(name: String): String? = field(name) as? String
    fun raw(name: String): String = rawOrNull(name) ?: missing(name, "JSON")
    fun rawOrNull(name: String): String? = field(name)?.let { encode(it) }
    fun bool(name: String): Boolean = boolOrNull(name) ?: missing(name, "true or false")
    fun boolOrNull(name: String): Boolean? = field(name) as? Boolean
    fun obj(name: String): Json = objOrNull(name) ?: missing(name, "an object")
    fun objOrNull(name: String): Json? = (field(name) as? Map<*, *>)?.let { Json(it) }
    fun list(name: String): List<Json> = (field(name) as? List<*>)?.map { Json(it) } ?: missing(name, "a list")
    fun longs(name: String): List<Long> = (field(name) as? List<*>)?.map { it as? Long ?: missing(name, "a list of whole numbers") } ?: missing(name, "a list")
    fun doubles(name: String): List<Double> = (field(name) as? List<*>)?.map { (it as? Number)?.toDouble() ?: missing(name, "a list of numbers") } ?: missing(name, "a list")
    fun bools(name: String): List<Boolean> = (field(name) as? List<*>)?.map { it as? Boolean ?: missing(name, "a list of booleans") } ?: missing(name, "a list")
    fun texts(name: String): List<String> = (field(name) as? List<*>)?.map { it as? String ?: missing(name, "a list of texts") } ?: missing(name, "a list")
    fun raws(name: String): List<String> = (field(name) as? List<*>)?.map { encode(it) } ?: missing(name, "a list")

    companion object {
        /** The value a JSON text holds: Map, List, String, Long, Double, Boolean or null. */
        fun parse(text: String): Json {
            val reader = Reader(text)
            val value = reader.value()
            reader.space()
            if (reader.at < text.length) throw IllegalStateException("text after the JSON value")
            return Json(value)
        }

        /** Append `"name":value` to an object under construction. A null value is left out. */
        fun put(b: StringBuilder, name: String, value: Any?) {
            if (value == null) return
            if (value is Double && !value.isFinite()) throw IllegalArgumentException("$name: must be a finite number")
            if (b.length > 1) b.append(',')
            quote(b, name)
            b.append(':')
            if (value is List<*>) {
                b.append('[')
                value.forEachIndexed { i, item ->
                    if (i > 0) b.append(',')
                    if (item is Double && !item.isFinite()) throw IllegalArgumentException("$name: must be a finite number")
                    if (item is String) quote(b, item) else if (item is KumiFile) file(b, item) else if (item is KumiNested) b.append(item.toJson()) else b.append(item.toString())
                }
                b.append(']')
            } else if (value is String) quote(b, value) else if (value is KumiFile) file(b, value) else if (value is KumiNested) b.append(value.toJson()) else b.append(value.toString())
        }

        private fun file(b: StringBuilder, f: KumiFile) {
            b.append("{\"name\":")
            quote(b, f.name)
            if (f.type != null) {
                b.append(",\"type\":")
                quote(b, f.type)
            }
            b.append(",\"base64\":")
            quote(b, f.base64)
            b.append('}')
        }

        private fun encode(v: Any?): String = when (v) {
            null -> "null"
            is String -> StringBuilder().also { quote(it, v) }.toString()
            is Boolean, is Number -> v.toString()
            is List<*> -> v.joinToString(",", "[", "]") { encode(it) }
            is Map<*, *> -> v.entries.joinToString(",", "{", "}") { (k, x) -> StringBuilder().also { quote(it, k.toString()) }.append(':').append(encode(x)).toString() }
            else -> StringBuilder().also { quote(it, v.toString()) }.toString()
        }

        private fun quote(b: StringBuilder, text: String) {
            b.append('"')
            for (c in text) {
                when {
                    c == '"' -> b.append("\\\"")
                    c == '\\' -> b.append("\\\\")
                    c == '\n' -> b.append("\\n")
                    c == '\r' -> b.append("\\r")
                    c == '\t' -> b.append("\\t")
                    c < ' ' -> b.append("\\u").append(c.code.toString(16).padStart(4, '0'))
                    else -> b.append(c)
                }
            }
            b.append('"')
        }
    }

    private class Reader(private val s: String) {
        var at = 0

        fun space() {
            while (at < s.length && (s[at] == ' ' || s[at] == '\n' || s[at] == '\r' || s[at] == '\t')) at++
        }

        private fun fail(): Nothing = throw IllegalStateException("not JSON at character $at")

        private fun take(c: Char) {
            if (at >= s.length || s[at] != c) fail()
            at++
        }

        fun value(): Any? {
            space()
            if (at >= s.length) fail()
            val c = s[at]
            return when {
                c == '{' -> obj()
                c == '[' -> list()
                c == '"' -> string()
                s.startsWith("true", at) -> { at += 4; true }
                s.startsWith("false", at) -> { at += 5; false }
                s.startsWith("null", at) -> { at += 4; null }
                else -> number()
            }
        }

        private fun obj(): Map<String, Any?> {
            val out = LinkedHashMap<String, Any?>()
            take('{')
            space()
            if (at < s.length && s[at] == '}') { at++; return out }
            while (true) {
                space()
                val key = string()
                space()
                take(':')
                out[key] = value()
                space()
                if (at < s.length && s[at] == ',') { at++; continue }
                take('}')
                return out
            }
        }

        private fun list(): List<Any?> {
            val out = ArrayList<Any?>()
            take('[')
            space()
            if (at < s.length && s[at] == ']') { at++; return out }
            while (true) {
                out.add(value())
                space()
                if (at < s.length && s[at] == ',') { at++; continue }
                take(']')
                return out
            }
        }

        private fun string(): String {
            take('"')
            val b = StringBuilder()
            while (true) {
                if (at >= s.length) fail()
                val c = s[at++]
                if (c == '"') return b.toString()
                if (c != '\\') { b.append(c); continue }
                if (at >= s.length) fail()
                when (val e = s[at++]) {
                    'n' -> b.append('\n')
                    'r' -> b.append('\r')
                    't' -> b.append('\t')
                    'b' -> b.append('\b')
                    'f' -> b.append('\u000C')
                    'u' -> {
                        if (at + 4 > s.length) fail()
                        b.append(s.substring(at, at + 4).toInt(16).toChar())
                        at += 4
                    }
                    else -> b.append(e)
                }
            }
        }

        private fun number(): Any {
            val start = at
            while (at < s.length && (s[at].isDigit() || s[at] == '-' || s[at] == '+' || s[at] == '.' || s[at] == 'e' || s[at] == 'E')) at++
            val text = s.substring(start, at)
            if (text.isEmpty()) fail()
            return text.toLongOrNull() ?: text.toDoubleOrNull() ?: fail()
        }
    }
}

/**
 * The app's scripts as functions. Every call blocks until the server has answered: call from a
 * background thread (on Android never from the main thread).
 *
 * `session` is the session cookie's value, or null when nobody is signed in: pass what
 * `onSession` handed out earlier. `onSession` is called when a call signed the caller in (the
 * new value) or out (null), on the thread that made the call. Keep the value where the
 * platform keeps secrets.
 */
class KumiClient(
    baseUrl: String,
    @Volatile var session: String? = null,
    @Volatile var onSession: ((String?) -> Unit)? = null,
    /** An API key to call with in place of a session, in an app that takes them: sent as `Authorization: Bearer <key>`. */
    @Volatile var apiKey: String? = null,
    /** Optional bearer token provider (e.g. for short-lived JWTs); called on every request and live reconnect, retrying once on 401 when refreshed. */
    @Volatile var getToken: (() -> String?)? = null,
) {
    /** Where the app is, without a trailing slash: "https://app.example.com". */
    val baseUrl: String = baseUrl.trimEnd('/')

    /** Update the static bearer token (normalizing empty string to null). */
    fun setToken(token: String?) {
        apiKey = token?.takeIf { it.isNotEmpty() }
    }

    private fun resolveToken(): String? = (getToken?.invoke() ?: apiKey)?.takeIf { it.isNotEmpty() }

    /**
     * Resolve a relative Kumi file URL (e.g. `/_kumi/files/...`) against `baseUrl`; absolute `http(s)://` URLs pass through unchanged.
     * Rejects protocol-relative URLs (`//...`), non-http(s) schemes (`javascript:`, `data:`), and path traversal segments (`..`, `%2e%2e`, `%2f`).
     */
    fun fileUrl(path: String): String {
        if (path.isEmpty()) return ""
        if (path.startsWith("http://", ignoreCase = true) || path.startsWith("https://", ignoreCase = true)) {
            return path
        }
        if (path.startsWith("//")) return ""
        val colon = path.indexOf(':')
        if (colon > 0) {
            val prefix = path.substring(0, colon)
            if (!prefix.contains('/') && !prefix.contains('?') && !prefix.contains('#')) return ""
        }
        val rel = if (path.startsWith("/")) path else "/$path"
        val pathOnly = rel.substringBefore('?').substringBefore('#')
        if (strays(pathOnly)) return ""
        return if (baseUrl.isEmpty()) rel else "$baseUrl$rel"
    }

    companion object {
        /** A value as one path segment or one query value. */
        fun enc(text: String): String = URLEncoder.encode(text, "UTF-8").replace("+", "%20")

        /**
         * True for a single encoded path segment that would stray across routes or proxies:
         * empty, ".", "..", a slash or backslash, a control character, or percent-encoded
         * traversal (including double-encoded "%2e%2e" or "%2f").
         */
        private fun badSegment(raw: String): Boolean {
            if (raw.isEmpty() || raw == "." || raw == "..") return true
            val decoded = try {
                java.net.URLDecoder.decode(raw.replace("+", "%2B"), "UTF-8")
            } catch (_: Exception) {
                return true
            }
            if (decoded.isEmpty() || decoded == "." || decoded == "..") return true
            for (c in decoded) {
                if (c.code < 0x20 || c.code == 0x7f || c == '/' || c == '\\') return true
            }
            val lower = decoded.lowercase()
            if (lower.contains("%2f") || lower.contains("%5c") || lower.contains("%7f")) return true
            var i = lower.indexOf('%')
            while (i >= 0 && i + 2 < lower.length) {
                val hi = lower[i + 1]
                val lo = lower[i + 2]
                val isHex = lo in '0'..'9' || lo in 'a'..'f'
                if ((hi == '0' || hi == '1') && isHex) return true
                i = lower.indexOf('%', i + 1)
            }
            val dots = lower.replace("%2e", ".")
            return dots == "." || dots == ".."
        }

        /**
         * True for a path that would not be sent as written: an empty segment, ".", "..",
         * a slash, backslash, control character, or percent-encoded traversal.
         * Such a call is answered here, as "invalid", and never sent.
         */
        fun strays(target: String): Boolean {
            val path = target.substringBefore('?')
            return path != "/" && path.split('/').drop(1).any { badSegment(it) }
        }

        /** A path with its query string: what follows the server's address. */
        fun target(path: String, query: List<Pair<String, String?>>): String {
            val b = StringBuilder(path)
            var first = true
            for ((key, value) in query) {
                if (value == null) continue
                b.append(if (first) '?' else '&').append(enc(key)).append('=').append(enc(value))
                first = false
            }
            return b.toString()
        }

        /** A page that answers this is not going to accept this caller on the next try either. */
        private fun refuses(status: Int): Boolean = status in 400..499 && status != 408 && status != 429
    }

    private fun open(method: String, target: String, body: String?, accept: String, token: String? = resolveToken()): HttpURLConnection {
        val c = URI(baseUrl + target).toURL().openConnection() as HttpURLConnection
        c.requestMethod = method
        c.instanceFollowRedirects = false
        c.useCaches = false
        c.connectTimeout = 15000
        c.setRequestProperty("Accept", accept)
        val held = session
        // Under both names of the cookie: a server in production reads the `__Host-` one, one in development the plain one.
        if (held != null) c.setRequestProperty("Cookie", "__Host-kumi_session=$held; kumi_session=$held")
        if (!token.isNullOrEmpty()) c.setRequestProperty("Authorization", "Bearer $token")
        if (body != null) {
            c.doOutput = true
            c.setRequestProperty("Content-Type", "application/json")
            c.outputStream.use { it.write(body.toByteArray(Charsets.UTF_8)) }
        }
        return c
    }

    /** Take a sign-in or sign-out from a response. */
    private fun note(c: HttpURLConnection) {
        for ((name, values) in c.headerFields ?: return) {
            if (name == null || !name.equals("Set-Cookie", ignoreCase = true)) continue
            // A server in production sets `__Host-kumi_session` and ends the cookie of the plain name in the same answer: the first one counts.
            val cookie = values.firstOrNull { it.startsWith("__Host-kumi_session=") } ?: values.firstOrNull { it.startsWith("kumi_session=") } ?: continue
            val value = cookie.substringAfter('=').substringBefore(';')
            val next = if (value.isEmpty()) null else value
            if (next != session) {
                session = next
                onSession?.invoke(next)
            }
        }
    }

    /** A call to a script that answers a file: its bytes, and what the headers say it is. */
    private fun <E> file(method: String, target: String, body: (() -> String)?, error: (String) -> E): KumiResult<KumiFileAnswer, E> {
        if (strays(target)) {
            val message = "a path parameter is empty, \".\" or \"..\": nothing was sent"
            return KumiResult.Failed(error("invalid"), KumiFailure("invalid", 0, message))
        }
        val payload = try {
            body?.invoke()
        } catch (e: IllegalArgumentException) {
            val msg = e.message ?: "invalid input"
            return KumiResult.Failed(error("invalid"), KumiFailure("invalid", 0, msg, msg))
        }
        try {
            val firstToken = resolveToken()
            var c = open(method, target, payload, "application/json", firstToken)
            var status = c.responseCode
            if (status == 401 && getToken != null) {
                val refreshed = try { resolveToken() } catch (_: Exception) { null }
                if (refreshed != null && refreshed != firstToken) {
                    c.errorStream?.close()
                    c.disconnect()
                    c = open(method, target, payload, "application/json", refreshed)
                    status = c.responseCode
                }
            }
            note(c)
            if (status in 200..299) {
                val bytes = c.inputStream.use { it.readBytes() }
                val type = (c.getHeaderField("Content-Type") ?: "").substringBefore(';').trim()
                return KumiResult.Ok(KumiFileAnswer(fileName(c.getHeaderField("Content-Disposition") ?: ""), type, bytes))
            }
            val text = c.errorStream?.use { it.readBytes().toString(Charsets.UTF_8) } ?: ""
            val json = try {
                Json.parse(text)
            } catch (e: Exception) {
                null
            }
            val code = json?.textOrNull("error") ?: "http-$status"
            return KumiResult.Failed(error(code), KumiFailure(code, status, json?.textOrNull("message") ?: text.take(200), json?.textOrNull("detail")))
        } catch (e: Exception) {
            return KumiResult.Failed(error("network-error"), KumiFailure("network-error", 0, e.toString()))
        }
    }

    /** The name in a `Content-Disposition` header: the encoded form when there is one. */
    private fun fileName(disposition: String): String {
        val encAt = disposition.indexOf("filename*=utf-8''", ignoreCase = true)
        if (encAt >= 0) {
            val encoded = disposition.substring(encAt + 17).substringBefore(';')
            if (encoded.isNotEmpty()) {
                try {
                    return java.net.URLDecoder.decode(encoded.replace("+", "%2B"), "UTF-8")
                } catch (e: Exception) {
                    // Not an encoding this reads: the plain form below.
                }
            }
        }
        val plainAt = disposition.indexOf("filename=\"", ignoreCase = true)
        return if (plainAt < 0) "file" else disposition.substring(plainAt + 10).substringBefore('"')
    }

    private fun <T, E> call(method: String, target: String, body: (() -> String)?, decode: (Json) -> T, error: (String) -> E): KumiResult<T, E> {
        if (strays(target)) {
            val message = "a path parameter is empty, \".\" or \"..\": nothing was sent"
            return KumiResult.Failed(error("invalid"), KumiFailure("invalid", 0, message))
        }
        val payload = try {
            body?.invoke()
        } catch (e: IllegalArgumentException) {
            val msg = e.message ?: "invalid input"
            return KumiResult.Failed(error("invalid"), KumiFailure("invalid", 0, msg, msg))
        }
        val answer: Pair<Int, String> = try {
            val firstToken = resolveToken()
            var c = open(method, target, payload, "application/json", firstToken)
            var code = c.responseCode
            if (code == 401 && getToken != null) {
                val refreshed = try { resolveToken() } catch (_: Exception) { null }
                if (refreshed != null && refreshed != firstToken) {
                    c.errorStream?.close()
                    c.disconnect()
                    c = open(method, target, payload, "application/json", refreshed)
                    code = c.responseCode
                }
            }
            note(c)
            val stream = if (code >= 400) c.errorStream else c.inputStream
            Pair(code, stream?.use { it.readBytes().toString(Charsets.UTF_8) } ?: "")
        } catch (e: Exception) {
            return KumiResult.Failed(error("network-error"), KumiFailure("network-error", 0, e.toString()))
        }
        val status = answer.first
        val text = answer.second
        if (status == 204 && text.isEmpty()) {
            return try {
                KumiResult.Ok(decode(Json(emptyMap<String, Any?>())))
            } catch (e: Exception) {
                KumiResult.Failed(error("decode-error"), KumiFailure("decode-error", status, e.toString()))
            }
        }
        val json = try {
            Json.parse(text)
        } catch (e: Exception) {
            null
        }
        if (status in 200..299) {
            if (json == null) {
                return KumiResult.Failed(error("decode-error"), KumiFailure("decode-error", status, text.take(200)))
            }
            return try {
                KumiResult.Ok(decode(json))
            } catch (e: Exception) {
                KumiResult.Failed(error("decode-error"), KumiFailure("decode-error", status, e.toString()))
            }
        }
        val code = json?.textOrNull("error") ?: "http-$status"
        return KumiResult.Failed(error(code), KumiFailure(code, status, json?.textOrNull("message") ?: text.take(200), json?.textOrNull("detail")))
    }

    /**
     * Keep a live page's output up to date, on a thread of its own. The page is fetched once
     * the stream is open, at the stream's first sign of life, and after every push; `onChange`
     * gets each result that differs from the one before, on that thread. A stream that ends is
     * opened again. A page that refuses the caller is reported once, as the error of an
     * ordinary call, and the subscription ends. `close()` on what this returns stops it.
     */
    private fun <T, E> watch(target: String, get: () -> KumiResult<T, E>, onChange: (KumiResult<T, E>) -> Unit): AutoCloseable {
        val stopped = AtomicBoolean(false)
        val connection = AtomicReference<HttpURLConnection?>(null)
        val thread = Thread {
            var last: KumiResult<T, E>? = null
            var backoff = 1000L
            var alive = true
            // Fetch the page and hand it on when it differs. False when the page refuses this caller.
            fun deliver(): Boolean {
                val result = get()
                if (stopped.get()) return false
                if (result != last) {
                    last = result
                    onChange(result)
                }
                return !(result is KumiResult.Failed<*> && refuses(result.failure.status))
            }
            // Nothing to subscribe to: the typed call says why, without sending anything.
            if (strays(target)) {
                deliver()
                return@Thread
            }
            while (alive && !stopped.get()) {
                var wait: Long
                try {
                    val c = open("GET", target, null, "text/event-stream, application/json")
                    // The server pings a silent stream every 20 seconds: a minute of nothing is a dead connection.
                    c.readTimeout = 60000
                    connection.set(c)
                    val status = c.responseCode
                    note(c)
                    if (status == 200 && (c.contentType ?: "").contains("text/event-stream")) {
                        backoff = 1000L
                        wait = 1000L
                        alive = deliver()
                        var pushed = false
                        var confirmed = false
                        val reader = c.inputStream.bufferedReader(Charsets.UTF_8)
                        while (alive && !stopped.get()) {
                            val line = reader.readLine() ?: break
                            if (line.isEmpty()) {
                                if (pushed) {
                                    pushed = false
                                    alive = deliver()
                                }
                                continue
                            }
                            // The first line of any kind proves the stream was subscribed: fetch once more.
                            if (!confirmed) {
                                confirmed = true
                                pushed = true
                            }
                            if (line.startsWith("event:")) {
                                if (line.substring(6).trim().let { it == "html" || it == "patch" }) pushed = true
                            } else if (line.startsWith("retry:")) {
                                val ms = line.substring(6).trim().toLongOrNull()
                                if (ms != null && ms > 0) wait = ms
                            }
                        }
                    } else {
                        // Refused. The typed call says why.
                        if (refuses(status)) alive = deliver()
                        backoff = minOf(backoff * 2, 60000L)
                        wait = backoff
                    }
                    c.disconnect()
                    connection.set(null)
                } catch (e: Exception) {
                    connection.set(null)
                    backoff = minOf(backoff * 2, 60000L)
                    wait = backoff
                }
                if (!alive || stopped.get()) break
                try {
                    Thread.sleep(wait)
                } catch (e: InterruptedException) {
                    break
                }
            }
        }
        thread.isDaemon = true
        thread.name = "kumi-watch"
        thread.start()
        return AutoCloseable {
            stopped.set(true)
            thread.interrupt()
            // Not on the caller's thread: closing a TLS connection writes to it, and Android
            // allows no network on its main thread, which is where a screen stops watching.
            val open = connection.getAndSet(null)
            if (open != null) {
                val closer = Thread { open.disconnect() }
                closer.isDaemon = true
                closer.name = "kumi-watch-close"
                closer.start()
            }
        }
    }
"#;

const KEYWORDS: &[&str] = &[
    "as",
    "break",
    "class",
    "continue",
    "do",
    "else",
    "false",
    "for",
    "fun",
    "if",
    "in",
    "interface",
    "is",
    "null",
    "object",
    "package",
    "return",
    "super",
    "this",
    "throw",
    "true",
    "try",
    "typealias",
    "typeof",
    "val",
    "var",
    "when",
    "while",
];

const CLIENT_MEMBERS: &[&str] = &[
    "baseUrl",
    "session",
    "onSession",
    "apiKey",
    "getToken",
    "setToken",
    "resolveToken",
    "fileUrl",
    "enc",
    "badSegment",
    "strays",
    "target",
    "refuses",
    "open",
    "note",
    "file",
    "fileName",
    "call",
    "watch",
];

/// A method name on `KumiClient` that neither is a keyword nor collides with `KumiClient` members.
fn method_ident(name: &str) -> String {
    if CLIENT_MEMBERS.contains(&name) { format!("{name}_") } else { ident(name) }
}

/// A name as Kotlin accepts it.
pub fn ident(name: &str) -> String {
    if KEYWORDS.contains(&name) { format!("`{name}`") } else { name.to_string() }
}

/// An error code as an enum constant: `not_a_draft` → `NOT_A_DRAFT`.
pub fn constant(code: &str) -> String {
    code.to_ascii_uppercase()
}

pub fn ty(t: Ty) -> &'static str {
    scalar(t, "Long", "Double", "String", "Boolean", "String")
}

fn list_reader(t: Ty) -> &'static str {
    match t {
        Ty::Int => "longs",
        Ty::Float => "doubles",
        Ty::Bool => "bools",
        Ty::Json => "raws",
        _ => "texts",
    }
}

/// How one field is read out of a JSON object.
fn read(name: &str, t: Ty, optional: bool) -> String {
    let f = match (t, optional) {
        (Ty::Int, false) => "long",
        (Ty::Int, true) => "longOrNull",
        (Ty::Float, false) => "double",
        (Ty::Float, true) => "doubleOrNull",
        (Ty::Text | Ty::Date | Ty::DateTime | Ty::Uuid, false) => "text",
        (Ty::Text | Ty::Date | Ty::DateTime | Ty::Uuid, true) => "textOrNull",
        (Ty::Json, false) => "raw",
        (Ty::Json, true) => "rawOrNull",
        (Ty::Bool, false) => "bool",
        (Ty::Bool, true) => "boolOrNull",
        // No output is a file; a value of a declared type is read by its own class.
        (Ty::File | Ty::Nested, _) => "text",
    };
    format!("j.{f}({})", quote(name, true))
}

/// A data class with its reader. `fields`: (name, wire_name, type, how it is read from `j`).
fn class(w: &mut String, name: &str, fields: &[(String, String, String, String)], input: bool) {
    if fields.is_empty() {
        // Kotlin has no data class without fields. Nothing is read from `j`, and Kotlin 1.9
        // warns about a parameter that is not used unless it is told.
        let _ = writeln!(w, "data object {name} {{\n    internal fun fromJson(@Suppress(\"UNUSED_PARAMETER\") j: Json): {name} = {name}\n}}");
        return;
    }
    let _ = writeln!(w, "data class {name}(");
    for (n, _, t, _) in fields {
        let default = match input {
            true if t.ends_with('?') => " = null",
            true if t.starts_with("List<") => " = emptyList()",
            _ => "",
        };
        let _ = writeln!(w, "    val {}: {t}{default},", ident(n));
    }
    let _ = writeln!(w, ") {{");
    if input {
        let _ = writeln!(w, "    internal fun toJson(): String {{\n        val b = StringBuilder(\"{{\")");
        for (n, wire, _, _) in fields {
            let _ = writeln!(w, "        Json.put(b, {}, {})", quote(wire, true), ident(n));
        }
        let _ = writeln!(w, "        return b.append('}}').toString()\n    }}");
    } else {
        let _ = writeln!(w, "    internal companion object {{\n        fun fromJson(j: Json): {name} = {name}(");
        for (n, _, _, r) in fields {
            let _ = writeln!(w, "            {} = {r},", ident(n));
        }
        let _ = writeln!(w, "        )\n    }}");
    }
    let _ = writeln!(w, "}}");
}

fn row(w: &mut String, name: &str, cols: &[Col]) {
    let fields: Vec<(String, String, String, String)> = cols
        .iter()
        .map(|c| (c.name.clone(), c.name.clone(), format!("{}{}", ty(c.ty), if c.nullable { "?" } else { "" }), read(&c.name, c.ty, c.nullable)))
        .collect();
    class(w, name, &fields, false);
}

/// The path as a string template over `input`.
pub fn path(s: &Script) -> String {
    let mut p = String::from("\"");
    for g in &s.spec.path {
        match g {
            Seg::Lit(l) => {
                p.push('/');
                let q = quote(l, true);
                p.push_str(&q[1..q.len() - 1]);
            }
            Seg::Param(name) => {
                let text = s.spec.input.iter().any(|f| &f.name == name && f.ty != Ty::Int);
                let _ = match text {
                    true => write!(p, "/${{KumiClient.enc(input.{})}}", ident(name)),
                    false => write!(p, "/${{input.{}}}", ident(name)),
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

/// The fields that travel in the query string, as `List<Pair<String, String?>>`.
pub fn query(s: &Script) -> String {
    let items: Vec<String> = s
        .rest()
        .iter()
        .filter(|f| !f.list)
        .map(|f| {
            let v = format!("input.{}", ident(&f.name));
            let text = match (f.ty, f.optional) {
                (Ty::Text | Ty::Date | Ty::DateTime | Ty::Uuid | Ty::Json, _) => v,
                (_, false) => format!("{v}.toString()"),
                (_, true) => format!("{v}?.toString()"),
            };
            format!("{} to {text}", quote(f.wire_name(), true))
        })
        .collect();
    // A list travels as one pair per item.
    let lists: String = s
        .rest()
        .iter()
        .filter(|f| f.list)
        .map(|f| {
            format!(
                " + input.{}{}.map {{ {} to it{} }}",
                ident(&f.name),
                if f.optional { ".orEmpty()" } else { "" },
                quote(f.wire_name(), true),
                if matches!(f.ty, Ty::Int | Ty::Bool | Ty::Float) { ".toString()" } else { "" }
            )
        })
        .collect();
    if !lists.is_empty() {
        return format!("listOf<Pair<String, String?>>({}){lists}", items.join(", "));
    }
    if items.is_empty() { "emptyList()".to_string() } else { format!("listOf({})", items.join(", ")) }
}

/// The page's address under the server, as an expression over `input`.
pub fn target(s: &Script) -> String {
    if s.rest().is_empty() { path(s) } else { format!("KumiClient.target({}, {})", path(s), query(s)) }
}

pub fn generate(app: &App, list: &[Script]) -> String {
    let mut o = String::new();
    let w = &mut o;
    let _ = writeln!(w, "// Generated by `kumi client kotlin` from the specs of `{}`. Do not edit: change a spec.toml and run it again.", app.name);
    let _ = writeln!(w, "@file:Suppress(\"unused\", \"PropertyName\", \"LocalVariableName\", \"RedundantVisibilityModifier\")\n\npackage kumi.client");
    w.push_str(RUNTIME);
    for s in list {
        let t = &s.ty;
        let func = method_ident(&s.func);
        let has_input = !s.spec.input.is_empty();
        let arg = if has_input { format!("input: {t}Input") } else { String::new() };
        let result = format!("KumiResult<{t}Output, {t}Error>");
        let decode = format!("{{ {t}Output.fromJson(it) }}, {{ {t}Error.of(it) }}");
        let _ = writeln!(w, "\n    /** {}{}{} */", s.headline(), if s.spec.doc.is_empty() { "" } else { " — " }, doc_line(&s.spec.doc));
        if s.spec.file_out.is_some() {
            // A script that answers a file returns its bytes, with the name and type.
            let _ = writeln!(w, "    fun {func}({arg}): KumiResult<KumiFileAnswer, {t}Error> =");
            let (method, target_, body) = if s.is_page() {
                ("\"GET\"".to_string(), target(s), "null")
            } else {
                (quote(&s.spec.method, true), path(s), if has_input { "{ input.toJson() }" } else { "{ \"{}\" }" })
            };
            let _ = writeln!(w, "        file({method}, {target_}, {body}, {{ {t}Error.of(it) }})");
            continue;
        }
        let _ = writeln!(w, "    fun {func}({arg}): {result} =");
        if s.is_page() {
            let _ = writeln!(w, "        call(\"GET\", {}, null, {decode})", target(s));
            if s.live {
                let _ = writeln!(w, "\n    /** `{func}`, kept up to date: `onChange` gets the output now and after every change, until `close()`. */");
                let _ = writeln!(w, "    fun watch{t}({arg}{}onChange: ({result}) -> Unit): AutoCloseable =", if has_input { ", " } else { "" });
                let _ = writeln!(w, "        watch({}, {{ {func}({}) }}, onChange)", target(s), if has_input { "input" } else { "" });
            }
        } else {
            let body = if has_input { "{ input.toJson() }" } else { "{ \"{}\" }" };
            let _ = writeln!(w, "        call({}, {}, {body}, {decode})", quote(&s.spec.method, true), path(s));
        }
    }
    let _ = writeln!(w, "}}");
    for s in list {
        let t = &s.ty;
        let _ = writeln!(w, "\n// {}", s.headline());
        if !s.spec.input.is_empty() {
            let fields: Vec<(String, String, String, String)> = s
                .spec
                .input
                .iter()
                .map(|f| {
                    (
                        f.name.clone(),
                        f.wire_name().to_string(),
                        if f.list {
                            format!("List<{}>{}", field_ty(t, f), if f.optional { "?" } else { "" })
                        } else {
                            format!("{}{}", field_ty(t, f), if f.optional { "?" } else { "" })
                        },
                        String::new(),
                    )
                })
                .collect();
            // Required fields first: an optional one has a default, and Kotlin wants those last
            // for calls without names. The order of the spec is kept within each group.
            let has_default = |f: &&(String, String, String, String)| f.2.ends_with('?') || f.2.starts_with("List<");
            let mut ordered: Vec<(String, String, String, String)> = fields.iter().filter(|f| !has_default(f)).cloned().collect();
            ordered.extend(fields.iter().filter(has_default).cloned());
            class(w, &format!("{t}Input"), &ordered, true);
        }
        // The script's declared types: a class each, written as JSON on the way in and read
        // from JSON on the way out.
        for def in &s.spec.types {
            let name = crate::client::nested_ty(t, &def.name);
            let _ = writeln!(w, "data class {name}(");
            for f in &def.fields {
                let (kt, default) = match (f.list, f.optional) {
                    (true, _) => (format!("List<{}>", field_ty(t, f)), " = emptyList()"),
                    (false, true) => (format!("{}?", field_ty(t, f)), " = null"),
                    (false, false) => (field_ty(t, f), ""),
                };
                let _ = writeln!(w, "    val {}: {kt}{default},", ident(&f.name));
            }
            let _ = writeln!(w, ") : KumiNested {{\n    override fun toJson(): String {{\n        val b = StringBuilder(\"{{\")");
            for f in &def.fields {
                let _ = writeln!(w, "        Json.put(b, {}, {})", quote(f.wire_name(), true), ident(&f.name));
            }
            let _ = writeln!(
                w,
                "        return b.append('}}').toString()\n    }}\n    internal companion object {{\n        fun fromJson(j: Json): {name} = {name}("
            );
            for f in &def.fields {
                let n = quote(f.wire_name(), true);
                let r = match (&f.obj, f.list, f.optional) {
                    (Some(o), true, _) => format!("j.list({n}).map {{ {}.fromJson(it) }}", crate::client::nested_ty(t, o)),
                    (Some(o), false, true) => format!("j.objOrNull({n})?.let {{ {}.fromJson(it) }}", crate::client::nested_ty(t, o)),
                    (Some(o), false, false) => format!("{}.fromJson(j.obj({n}))", crate::client::nested_ty(t, o)),
                    (None, true, _) => format!("j.{}({n})", list_reader(f.ty)),
                    (None, false, opt) => read(f.wire_name(), f.ty, opt),
                };
                let _ = writeln!(w, "            {} = {r},", ident(&f.name));
            }
            let _ = writeln!(w, "        )\n    }}\n}}");
        }
        for (name, cols) in &s.rows {
            row(w, name, cols);
        }
        let fields: Vec<(String, String, String, String)> = s
            .spec
            .output
            .iter()
            .map(|f| {
                let wire = f.wire_name();
                let n = quote(wire, true);
                match &f.ty {
                    OutTy::Scalar(x, opt) => (f.name.clone(), wire.to_string(), format!("{}{}", ty(*x), if *opt { "?" } else { "" }), read(wire, *x, *opt)),
                    OutTy::Row(q) => (f.name.clone(), wire.to_string(), s.row_ty(q), format!("{}.fromJson(j.obj({n}))", s.row_ty(q))),
                    OutTy::OptRow(q) => {
                        (f.name.clone(), wire.to_string(), format!("{}?", s.row_ty(q)), format!("j.objOrNull({n})?.let {{ {}.fromJson(it) }}", s.row_ty(q)))
                    }
                    OutTy::Rows(q) => {
                        (f.name.clone(), wire.to_string(), format!("List<{}>", s.row_ty(q)), format!("j.list({n}).map {{ {}.fromJson(it) }}", s.row_ty(q)))
                    }
                    OutTy::List(x) => (f.name.clone(), wire.to_string(), format!("List<{}>", ty(*x)), format!("j.{}({n})", list_reader(*x))),
                    OutTy::Obj(o, false) => {
                        (f.name.clone(), wire.to_string(), crate::client::nested_ty(t, o), format!("{}.fromJson(j.obj({n}))", crate::client::nested_ty(t, o)))
                    }
                    OutTy::Obj(o, true) => (
                        f.name.clone(),
                        wire.to_string(),
                        format!("{}?", crate::client::nested_ty(t, o)),
                        format!("j.objOrNull({n})?.let {{ {}.fromJson(it) }}", crate::client::nested_ty(t, o)),
                    ),
                    OutTy::Objs(o) => (
                        f.name.clone(),
                        wire.to_string(),
                        format!("List<{}>", crate::client::nested_ty(t, o)),
                        format!("j.list({n}).map {{ {}.fromJson(it) }}", crate::client::nested_ty(t, o)),
                    ),
                }
            })
            .collect();
        class(w, &format!("{t}Output"), &fields, false);
        let names: Vec<String> = s.errors.iter().map(|e| constant(e)).collect();
        let _ = writeln!(w, "enum class {t}Error {{\n    {};\n", names.join(", "));
        let _ = writeln!(w, "    internal companion object {{\n        fun of(code: String): {t}Error = when (code) {{");
        for e in s.errors.iter().filter(|e| **e != s.catch_all) {
            let _ = writeln!(w, "            {} -> {}", quote(e, true), constant(e));
        }
        let _ = writeln!(w, "            else -> {}\n        }}\n    }}\n}}", constant(&s.catch_all));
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
