"""The content site (SPEC.md next to this file), as the harness needs to know it.

run.py loads this file and calls `verify`, `check_load` and `measure` with itself as `h`, for its
helpers (h.start_server, h.fresh_db, h.Fail, ...). report.py reads the constants and calls `report`.
See ../../README.md, "Adding an app".

What is compared is the **normalised form** of a page (SPEC.md, "What is compared"), made by
`Page` below from the HTML an implementation sends, against the same form written from the
database by `Site`. Markup is free; what a reader sees, and where the links go, is not.
"""

import os
import re
import socket
import sqlite3
import statistics
import time
import zlib
from html.parser import HTMLParser
from pathlib import Path

HERE = Path(__file__).resolve().parent

ORDER = 4
TITLE = "Content site"
SUMMARY = "A read-heavy, server-rendered site: a paginated listing of articles, an article page, a tag page and a search by title prefix, in a shared layout with a stylesheet."
# Loaded with wrk, one page type at a time (SPEC.md, "What the harness measures").
ENDPOINTS = [
    ("home", "1. `GET /?page=N`"),
    ("article", "2. `GET /articles/:slug`"),
    ("tag", "3. `GET /tags/:slug?page=N`"),
    ("search", "4. `GET /search?q=prefix`"),
]
SEED_ROWS = {"authors": 50, "tags": 40, "articles": 2000, "article_tags": 6000}
HEADLINE_CHARTS = ("requests", "ttfb")

HOW_TO_READ = [
    "**The app** is the one in [SPEC.md](../apps/content/SPEC.md): four kinds of page in one layout with a stylesheet, rendered from the database on every request: 2,000 articles of about 6 KB each, 50 authors, 40 tags.",
    "**Requests per second** here is pages per second: a list of 20 cards with their authors and tags (home, tag, search) or one article with its 14 paragraphs. The addresses rotate: 100 home pages, 2,000 articles, 320 tag pages, 26 searches.",
    "**Before anything is measured** the harness requests pages of every kind and compares what a reader sees (the text in order, every link with its address, the title, each paragraph in its own `<p>`) with what the database says must be there. One difference stops the run.",
    "**The default start is each framework's production default.** For Rails that includes the fragment cache its guides tell a site to use, kept in the database Rails sets up for it. The section \"Without a cache\" shows the same pages with that cache switched off, next to the frameworks that have none.",
    "**Time to first byte** is measured by the harness's own client on one connection, one request after another, so it shows what one request costs when nothing else is going on.",
    "**Bytes per page** counts what the server sends for the page and for every stylesheet and script the page asks a browser to load, each fetched once, and what of it arrives compressed when the client offers gzip.",
]
CAVEATS = [
    "No proxy and no CDN in front, so nothing here says what a visitor far away would see: the network and the cache in front usually matter more than the app server.",
    "Nothing is written while it runs, the whole database fits in memory, and no page needs a session.",
    "The pages need no JavaScript. A framework that ships a script by default ships it here, and its bytes are counted; what such a script does for the second page view in a real browser is not credited.",
    "Search is a prefix match on an indexed column, not full-text search.",
]

PER_PAGE = 20
SITE = "Field Notes"
NAV = ["Architecture", "Bicycles", "Cartography", "Design", "Economics"]
HEADER = "[Field Notes](/) " + " ".join(f"[{name}](/tags/{name.lower()})" for name in NAV) + " Search"
FOOTER = "Field Notes: a made-up site for measuring web frameworks."
# The pages whose bytes are counted, and the ones a cold start is timed to.
SAMPLE_ARTICLE = 1000


# ---------------------------------------------------------------- an HTTP client that can be timed


class Response:
    """One answer: `body` as the browser uses it, `wire` as the bytes of the body that crossed the socket."""

    def __init__(self, status, headers, wire, first, total):
        self.status, self.headers, self.wire = status, headers, wire
        self.first_byte_seconds, self.seconds = first, total
        self.encoding = headers.get("content-encoding", "").lower()
        self.body = zlib.decompress(wire, 47) if self.encoding in ("gzip", "deflate") and wire else wire
        self.content_type = headers.get("content-type", "")

    @property
    def text(self):
        return self.body.decode("utf-8", "replace")


class Client:
    """HTTP/1.1 GETs on one connection, each timed from the write of the request to the first and to the last byte of the answer."""

    def __init__(self, port, timeout=30):
        self.port, self.timeout, self.sock, self.rest = port, timeout, None, b""

    def connect(self):
        self.close()
        self.sock = socket.create_connection(("127.0.0.1", self.port), timeout=self.timeout)
        self.sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        self.rest = b""

    def close(self):
        if self.sock is not None:
            try:
                self.sock.close()
            except OSError:
                pass
        self.sock = None

    def _more(self):
        chunk = self.sock.recv(1 << 16)
        if not chunk:
            raise ConnectionError("the server closed the connection in the middle of an answer")
        return chunk

    def get(self, path, gzip=False, accept="text/html", retry=True):
        fresh = self.sock is None
        if fresh:
            self.connect()
        request = f"GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{self.port}\r\nAccept: {accept}\r\n" + ("Accept-Encoding: gzip\r\n" if gzip else "") + "\r\n"
        try:
            t0 = time.perf_counter()
            self.sock.sendall(request.encode())
            buf = self.rest
            first = None
            while b"\r\n\r\n" not in buf:
                buf += self._more()
                first = first or time.perf_counter()
            head, _, rest = buf.partition(b"\r\n\r\n")
            lines = head.decode("latin-1").split("\r\n")
            status = int(lines[0].split()[1])
            headers = {}
            for line in lines[1:]:
                key, _, value = line.partition(":")
                headers[key.strip().lower()] = value.strip()
            if "chunked" in headers.get("transfer-encoding", "").lower():
                wire = b""
                while True:
                    while b"\r\n" not in rest:
                        rest += self._more()
                    size, _, rest = rest.partition(b"\r\n")
                    n = int(size.split(b";")[0], 16)
                    while len(rest) < n + 2:
                        rest += self._more()
                    wire, rest = wire + rest[:n], rest[n + 2 :]
                    if n == 0:
                        break
            elif "content-length" in headers:
                n = int(headers["content-length"])
                while len(rest) < n:
                    rest += self._more()
                wire, rest = rest[:n], rest[n:]
            else:  # no length: the body ends when the connection does
                wire = rest
                while chunk := self.sock.recv(1 << 16):
                    wire += chunk
                rest = b""
                headers["connection"] = "close"
            total = time.perf_counter()
        except (ConnectionError, socket.timeout, OSError):
            self.close()
            if fresh or not retry:
                raise
            return self.get(path, gzip, accept, retry=False)  # a kept connection the server had closed: once more on a new one
        self.rest = rest
        if headers.get("connection", "").lower() == "close":
            self.close()
        return Response(status, headers, wire, (first or total) - t0, total - t0)


def own_address(href, port):
    """The path of an address this server answers: written from the root, or in full with the server's own origin
    (Laravel's `@vite` and `asset()` write `http://127.0.0.1:<port>/...`). None for any other host."""
    origin = f"http://127.0.0.1:{port}"
    if href.startswith(origin + "/"):
        return href[len(origin) :]
    return href if href.startswith("/") and not href.startswith("//") else None


def get(port, path, gzip=False, accept="text/html"):
    client = Client(port)
    try:
        return client.get(path, gzip, accept)
    finally:
        client.close()


# ---------------------------------------------------------------- the normalised form of a page

# Elements that do not break a line of text. The start and the end of every other element count as white space.
INLINE = {"a", "span", "strong", "em", "b", "i", "small", "time", "mark", "abbr", "cite", "code", "u", "s", "sub", "sup", "label"}
REGIONS = ("header", "main", "footer")
OPEN, CLOSE = "", ""  # around the text of a link, until the text is put together


def squash(text):
    """White space in any amount becomes one space; none at the ends."""
    return " ".join(text.split())


def link_address(href):
    """An address as it is compared: `?page=1` is the page without `page` (SPEC.md, "Paging")."""
    href = re.sub(r"([?&])page=1(?=&|$)", r"\1", href or "")
    return re.sub(r"[?&]$", "", href.replace("?&", "?"))


def finish(pieces):
    text = squash("".join(pieces))
    text = re.sub(rf"{OPEN} ", OPEN, text)
    text = re.sub(rf" ({CLOSE})", r"\1", text)
    return text.replace(OPEN, "[").replace(CLOSE, "]")


class Page(HTMLParser):
    """The normalised form of one HTML page.

    title        the text of <title>, white space squashed
    header, main, footer
                 the text of the first <header>, <main> and <footer> element: character references
                 decoded, comments, scripts and styles left out, a link written `[text](address)`,
                 the start and end of every element that is not inline counted as white space,
                 white space squashed. An address ending in `?page=1` is written without it.
    paragraphs   the text of every <p> inside <main>, in order, each in that same form
    stylesheets  the address of every <link rel="stylesheet">
    scripts      the address of every <script src>, every <link rel="modulepreload"> and every
                 module of an inline import map
    forms        every <form> in the header: its attributes, its inputs and the text of its buttons
    lang, charset, viewport, doctype
    """

    def __init__(self, text):
        super().__init__(convert_charrefs=True)
        self.doctype = self.lang = self.charset = self.viewport = None
        self.title = None
        self.stylesheets, self.scripts, self.forms, self.paragraphs = [], [], [], []
        self.regions = {name: None for name in REGIONS}
        self._region = self._paragraph = self._button = self._importmap = None
        self._depth = self._skip = 0
        self._in_title = False
        self.feed(text)
        self.close()
        self.title = squash(self.title) if self.title is not None else None
        for name in REGIONS:
            setattr(self, name, finish(self.regions[name]) if self.regions[name] is not None else None)
        self.paragraphs = [finish(p) for p in self.paragraphs]

    def handle_decl(self, decl):
        self.doctype = decl

    def _emit(self, text):
        if self._region is not None:
            self.regions[self._region].append(text)
        if self._paragraph is not None:
            self._paragraph.append(text)

    def handle_starttag(self, tag, attrs):
        a = dict(attrs)
        if tag == "html":
            self.lang = a.get("lang")
        elif tag == "meta":
            if "charset" in a:
                self.charset = (a["charset"] or "").lower()
            if (a.get("name") or "").lower() == "viewport":
                self.viewport = a.get("content")
        elif tag == "link":
            rel = (a.get("rel") or "").lower().split()
            if "stylesheet" in rel and a.get("href"):
                self.stylesheets.append(a["href"])
            if "modulepreload" in rel and a.get("href"):
                self.scripts.append(a["href"])
        elif tag == "title" and self.title is None:
            self._in_title, self.title = True, ""
        elif tag == "script":
            if a.get("src"):
                self.scripts.append(a["src"])
            elif (a.get("type") or "").lower() == "importmap":
                self._importmap = []
            self._skip += 1
        elif tag in ("style", "template"):
            self._skip += 1
        if self._region is None and tag in REGIONS and self.regions[tag] is None:
            self._region, self._depth, self.regions[tag] = tag, 0, []
        elif tag == self._region:
            self._depth += 1
        if self._region is None:
            return
        if tag == "a":
            self._href = a.get("href")
            self._emit(OPEN)
        elif tag not in INLINE:
            self._emit(" ")
        if tag == "p" and self._region == "main":
            self._paragraph = []
        elif tag == "form" and self._region == "header":
            self.forms.append({"attrs": a, "inputs": [], "buttons": []})
        elif tag == "input" and self.forms and self._region == "header":
            self.forms[-1]["inputs"].append(a)
        elif tag == "button" and self.forms and self._region == "header":
            self._button = []

    def handle_endtag(self, tag):
        if tag == "title":
            self._in_title = False
        elif tag == "script":
            self._skip = max(self._skip - 1, 0)
            if self._importmap is not None:
                import json

                try:
                    found = json.loads("".join(self._importmap))
                    self.scripts += [v for v in found.get("imports", {}).values() if isinstance(v, str)]
                    self.scripts += [v for scope in found.get("scopes", {}).values() for v in scope.values() if isinstance(v, str)]
                except ValueError:
                    pass
                self._importmap = None
        elif tag in ("style", "template"):
            self._skip = max(self._skip - 1, 0)
        if self._region is None:
            return
        if tag == "a":
            self._emit(f"{CLOSE}({link_address(getattr(self, '_href', None))})")
        elif tag not in INLINE:
            self._emit(" ")
        if tag == "p" and self._paragraph is not None:
            self.paragraphs.append(self._paragraph)
            self._paragraph = None
        elif tag == "button" and self._button is not None:
            self.forms[-1]["buttons"].append(squash("".join(self._button)))
            self._button = None
        if tag == self._region:
            if self._depth == 0:
                self._region = None
            else:
                self._depth -= 1

    def handle_data(self, data):
        if self._in_title:
            self.title += data
        elif self._importmap is not None:
            self._importmap.append(data)
        elif not self._skip:
            self._emit(data)
            if self._button is not None:
                self._button.append(data)

    def assets(self):
        """Every stylesheet and script the page asks a browser to load, each once, in order."""
        return list(dict.fromkeys(self.stylesheets)), list(dict.fromkeys(self.scripts))


# ---------------------------------------------------------------- what the database says a page must show


def day(ms):
    return time.strftime("%Y-%m-%d", time.gmtime(ms // 1000))


class Site:
    """The pages of SPEC.md in normalised form, written from the database."""

    def __init__(self, db, cannot=()):
        self.con = sqlite3.connect(db)
        self.cannot = set(cannot)

    def close(self):
        self.con.close()

    def tags_of(self, article_id):
        rows = self.con.execute("SELECT tags.name, tags.slug FROM article_tags JOIN tags ON tags.id = article_tags.tag_id WHERE article_tags.article_id = ? ORDER BY tags.id", (article_id,))
        return [f"[{squash(name)}](/tags/{slug})" for name, slug in rows]

    def card(self, article_id):
        title, slug, summary, ms, author = self.con.execute(
            "SELECT articles.title, articles.slug, articles.summary, articles.published_ms, authors.name FROM articles JOIN authors ON authors.id = articles.author_id WHERE articles.id = ?", (article_id,)
        ).fetchone()
        tags = [] if "card_tags" in self.cannot else self.tags_of(article_id)
        return " ".join([f"[{squash(title)}](/articles/{slug})", f"{author} · {day(ms)}", squash(summary)] + tags)

    def paging(self, base, page, pages):
        parts = [f"[Newer]({link_address(f'{base}?page={page - 1}')})"] if page > 1 else []
        parts.append(f"Page {page} of {pages}")
        if page < pages:
            parts.append(f"[Older]({base}?page={page + 1})")
        return " ".join(parts)

    @staticmethod
    def pages(total):
        return max(1, -(-total // PER_PAGE))

    def home(self, page):
        total = self.con.execute("SELECT COUNT(*) FROM articles").fetchone()[0]
        ids = [r[0] for r in self.con.execute("SELECT id FROM articles ORDER BY id DESC LIMIT ? OFFSET ?", (PER_PAGE, (page - 1) * PER_PAGE))]
        main = " ".join(["Latest articles"] + [self.card(i) for i in ids] + [self.paging("/", page, self.pages(total))])
        return {"title": SITE if page == 1 else f"{SITE}, page {page}", "main": main}

    def tag(self, slug, page):
        tag_id, name = self.con.execute("SELECT id, name FROM tags WHERE slug = ?", (slug,)).fetchone()
        total = self.con.execute("SELECT COUNT(*) FROM article_tags WHERE tag_id = ?", (tag_id,)).fetchone()[0]
        ids = [r[0] for r in self.con.execute("SELECT article_id FROM article_tags WHERE tag_id = ? ORDER BY article_id DESC LIMIT ? OFFSET ?", (tag_id, PER_PAGE, (page - 1) * PER_PAGE))]
        count = "1 article" if total == 1 else f"{total} articles"
        main = " ".join([squash(name), count] + [self.card(i) for i in ids] + [self.paging(f"/tags/{slug}", page, self.pages(total))])
        return {"title": f"{squash(name)} | {SITE}", "main": main}

    def search(self, q):
        upper = q[:-1] + chr(ord(q[-1]) + 1)
        ids = [r[0] for r in self.con.execute("SELECT id FROM articles WHERE title_key >= ? AND title_key < ? ORDER BY title_key, id LIMIT ?", (q, upper, PER_PAGE))]
        main = " ".join([f"Search: {q}"] + ([self.card(i) for i in ids] or ["No articles."]))
        return {"title": f"Search: {q} | {SITE}", "main": squash(main)}

    def article(self, slug):
        article_id, title, body, ms, author_id, author, bio = self.con.execute(
            "SELECT articles.id, articles.title, articles.body, articles.published_ms, authors.id, authors.name, authors.bio FROM articles JOIN authors ON authors.id = articles.author_id WHERE articles.slug = ?", (slug,)
        ).fetchone()
        paragraphs = [squash(p) for p in body.split("\n\n")]
        more = [f"[{squash(t)}](/articles/{s})" for t, s in self.con.execute("SELECT title, slug FROM articles WHERE author_id = ? AND id != ? ORDER BY id DESC LIMIT 5", (author_id, article_id))]
        main = " ".join([squash(title), f"{author} · {day(ms)}"] + self.tags_of(article_id) + paragraphs + [author, squash(bio), f"More by {author}"] + more)
        return {"title": f"{squash(title)} | {SITE}", "main": main, "paragraphs": paragraphs}

    def slug(self, article_id):
        return self.con.execute("SELECT slug FROM articles WHERE id = ?", (article_id,)).fetchone()[0]

    def addresses(self, endpoint):
        """The addresses load.lua sends for a page type, in its order (SPEC.md, "What the harness measures")."""
        if endpoint == "home":
            total = self.con.execute("SELECT COUNT(*) FROM articles").fetchone()[0]
            return [f"/?page={n}" for n in range(1, self.pages(total) + 1)]
        if endpoint == "article":
            return [f"/articles/{slug}" for (slug,) in self.con.execute("SELECT slug FROM articles ORDER BY id")]
        if endpoint == "tag":
            rows = self.con.execute("SELECT tags.slug, (SELECT COUNT(*) FROM article_tags WHERE tag_id = tags.id) FROM tags ORDER BY tags.id").fetchall()
            return [f"/tags/{slug}?page={n}" for slug, total in rows for n in range(1, self.pages(total) + 1)]
        if endpoint == "search":
            return [f"/search?q={prefix}" for (prefix,) in self.con.execute("SELECT DISTINCT substr(title_key, 1, 3) FROM articles ORDER BY 1")]
        raise ValueError(endpoint)

    def expected(self, address):
        """The page behind one of those addresses."""
        path, _, query = address.partition("?")
        args = dict(pair.split("=", 1) for pair in query.split("&") if pair)
        if path == "/":
            return self.home(int(args.get("page", 1)))
        if path.startswith("/articles/"):
            return self.article(path[len("/articles/") :])
        if path.startswith("/tags/"):
            return self.tag(path[len("/tags/") :], int(args.get("page", 1)))
        return self.search(args["q"])


_required = {}


def required_bytes(db):
    """Per page type: the mean number of bytes of text a correct page must show, over the addresses that are loaded."""
    if not _required:
        site = Site(db)
        for endpoint, _ in ENDPOINTS:
            sizes = [len(site.expected(address)["main"].encode()) for address in site.addresses(endpoint)]
            _required[endpoint] = int(statistics.mean(sizes))
        site.close()
    return dict(_required)


# ---------------------------------------------------------------- verify


def difference(got, want):
    """Where two texts part, with what is around it."""
    if got is None:
        return f"missing; expected {want[:120]!r}"
    n = next((i for i, (a, b) in enumerate(zip(got, want)) if a != b), min(len(got), len(want)))
    return f"they differ at character {n}: got {got[max(n - 50, 0) : n + 70]!r}, expected {want[max(n - 50, 0) : n + 70]!r}"


def verify(h, impl, work, ports):
    """Check the running implementation against SPEC.md. Returns, per page type, the bytes of text a correct page must show.

    Raises h.Fail with every difference found.
    """
    db = h.fresh_db(impl, work)
    cannot = impl.cfg.get("cannot", [])
    unknown = set(cannot) - {"card_tags", "page_title", "paragraphs"}
    if unknown:
        raise h.Fail(f"{impl.id}: bench.json declares `cannot` {sorted(unknown)}; SPEC.md knows card_tags, page_title and paragraphs")
    site = Site(db, cannot)
    css = (HERE / "site.css").read_bytes()
    wrong = []
    stylesheets = {}

    def check(what, got, want):
        if got != want:
            wrong.append(f"{what}: got {str(got)[:300]!r}, expected {str(want)[:300]!r}")

    def same_text(what, got, want):
        if got != want:
            wrong.append(f"{what}: {difference(got, want)}")

    port = ports.take()
    p, _ = h.start_server(impl, db, port, work)
    try:

        def layout(what, r):
            """What every page has, error pages included."""
            ctype = [part.strip().lower() for part in r.content_type.split(";")]
            check(f"{what}: content type", (ctype[0], "charset=utf-8" in ctype[1:]), ("text/html", True))
            page = Page(r.text)
            check(f"{what}: doctype", (page.doctype or "").lower(), "doctype html")
            check(f"{what}: <html lang>", page.lang, "en")
            check(f"{what}: <meta charset>, where the page has one", page.charset or "utf-8", "utf-8")
            check(f"{what}: <meta name=viewport>, spaces aside", (page.viewport or "").replace(" ", ""), "width=device-width,initial-scale=1")
            same_text(f"{what}: the header", page.header, HEADER)
            same_text(f"{what}: the footer", page.footer, FOOTER)
            form = next((f for f in page.forms if f["attrs"].get("action") == "/search"), None)
            if form is None:
                wrong.append(f"{what}: the header has no <form action=\"/search\">")
            else:
                check(f"{what}: the search form's method", (form["attrs"].get("method") or "get").lower(), "get")
                texts = [i for i in form["inputs"] if (i.get("type") or "text").lower() in ("text", "search")]
                check(f"{what}: the search form's text inputs (name, value)", [(i.get("name"), i.get("value") or "") for i in texts], [("q", "")])
                check(f"{what}: the search form's buttons", form["buttons"], ["Search"])
            for href in page.stylesheets:
                if href not in stylesheets:
                    stylesheets[href] = get(port, own_address(href, port), accept="text/css,*/*").body if own_address(href, port) else None
            if css not in [stylesheets[href] for href in page.stylesheets]:
                wrong.append(f"{what}: none of the stylesheets it links ({', '.join(page.stylesheets) or 'none'}) is site.css, byte for byte")
            return page

        def good(what, address, want=None):
            want = want or site.expected(address)
            r = get(port, address)
            check(f"{what} {address}: status", r.status, 200)
            if r.status != 200:
                return None
            page = layout(f"{what} {address}", r)
            if "page_title" not in cannot:
                same_text(f"{what} {address}: <title>", page.title, want["title"])
            same_text(f"{what} {address}: what <main> shows", page.main, want["main"])
            if "paragraphs" in want and "paragraphs" not in cannot:
                at = next((i for i in range(len(page.paragraphs)) if page.paragraphs[i : i + len(want["paragraphs"])] == want["paragraphs"]), None)
                if at is None:
                    wrong.append(f"{what} {address}: the {len(want['paragraphs'])} paragraphs of the body are not each in a <p> of their own, in order ({len(page.paragraphs)} <p> elements in <main>)")
            return r

        def bad(what, address, status):
            r = get(port, address)
            check(f"{what} {address}: status", r.status, status)
            if r.status == status:
                page = layout(f"{what} {address}", r)
                if not page.title:
                    wrong.append(f"{what} {address}: the error page has no <title>")

        # 0. ping
        r = get(port, "/ping", accept="application/json")
        check("0 ping", (r.status, r.body), (200, b'{"ok":true}'))
        check("0 ping: content type", r.content_type.split(";")[0].strip(), "application/json")

        # 1. the listing. Page 4 has article 1940, whose title must be escaped.
        last = site.pages(SEED_ROWS["articles"])
        for address in ("/", "/?page=1", "/?page=2", "/?page=4", f"/?page={last}"):
            r = good("1 home", address)
            if address == "/?page=4" and r is not None:
                for raw in ("<notes>", "R&D "):
                    if raw in r.text:
                        wrong.append(f"1 home {address}: {raw!r} is on the page unescaped")
        for address in ("/?page=0", f"/?page={last + 1}", "/?page=abc", "/?page=1.5", "/?page=-1", "/?page=2x"):
            bad("1 home", address, 404)

        # 2. the article. Article 97 has a title and a first paragraph that must be escaped.
        for article_id in (1, 97, SAMPLE_ARTICLE, SEED_ROWS["articles"]):
            r = good("2 article", f"/articles/{site.slug(article_id)}")
            if article_id == 97 and r is not None:
                for raw in ("<notes>", "R&D ", "3 < 5", '"they"', '"part 97"'):
                    if raw in r.text:
                        wrong.append(f"2 article 97: {raw!r} is on the page unescaped")
        bad("2 article", "/articles/no-such-article", 404)
        bad("2 article", f"/articles/{site.slug(1)}x", 404)

        # 3. the tag page: 150 articles, 8 pages, the last with 10.
        for address in ("/tags/architecture", "/tags/architecture?page=2", "/tags/architecture?page=8", "/tags/numbers?page=3", "/tags/zoology?page=1"):
            good("3 tag", address)
        for address in ("/tags/no-such-tag", "/tags/architecture?page=9", "/tags/architecture?page=0", "/tags/architecture?page=abc"):
            bad("3 tag", address, 404)

        # 4. the search. `tidy r` finds article 97 and its escaped title first; `z` ends in the last letter.
        for address, q in (("/search?q=amb", "amb"), ("/search?q=AMB", "amb"), ("/search?q=%20%20Amber%20h%20", "amber h"), ("/search?q=tidy+r", "tidy r"), ("/search?q=z", "z"), ("/search?q=zzz", "zzz"), ("/search?q=" + "a" * 40, "a" * 40), ("/search?q=part%209", "part 9")):
            good("4 search", address, site.search(q))
        for address in ("/search", "/search?q=", "/search?q=%20%20", "/search?q=amb%25", "/search?q=am%2Cb", "/search?q=" + "a" * 41, "/search?q=caf%C3%A9", "/search?q=a_b"):
            bad("4 search", address, 422)
    finally:
        h.stop(p)
    check("the journal mode", site.con.execute("PRAGMA journal_mode").fetchone()[0], "wal")
    for table, rows in SEED_ROWS.items():
        check(f"rows in {table} after the requests", site.con.execute(f"SELECT COUNT(*) FROM {table}").fetchone()[0], rows)
    site.close()
    if wrong:
        raise h.Fail(f"{impl.id} does not follow SPEC.md ({len(wrong)} differences):\n  " + "\n  ".join(wrong[:40]))
    return required_bytes(db)


def check_load(h, impl, endpoint, db, measured, warm, opts):
    """After a load run: nothing may have been written. The same rows, and no table the schema does not have."""
    con = sqlite3.connect(db)
    counts = {table: con.execute(f"SELECT COUNT(*) FROM {table}").fetchone()[0] for table in SEED_ROWS}
    con.close()
    if counts != SEED_ROWS:
        raise h.Fail(f"{impl.id} {endpoint}: the database changed under load: {counts}")
    reference = Path(db).parent / f"{impl.app.id}-reference.db"
    if reference.exists() and h.user_schema(db) != h.user_schema(reference):
        raise h.Fail(f"{impl.id} {endpoint}: the database no longer has exactly the tables and indexes of schema.sql")


# ---------------------------------------------------------------- the app's own measures

UNCACHED = "run-uncached.sh"


def percentile(values, p):
    ordered = sorted(values)
    return ordered[min(len(ordered) - 1, int(len(ordered) * p / 100))]


def byte_pages(site):
    return {"home": "/", "article": f"/articles/{site.slug(SAMPLE_ARTICLE)}", "tag": "/tags/architecture", "search": "/search?q=amb"}


def measure_bytes(port, pages):
    """Per page: the HTML, and every stylesheet and script it asks for, each fetched once, plain and with gzip offered."""
    out = {}
    for key, address in pages.items():
        plain, packed = get(port, address), get(port, address, gzip=True)
        styles, scripts = Page(plain.text).assets()
        entry = {"address": address, "html": len(plain.body), "html_wire": len(packed.wire), "html_encoding": packed.encoding or "identity", "requests": 1, "css": 0, "css_wire": 0, "js": 0, "js_wire": 0, "assets": []}
        for kind, addresses in (("css", styles), ("js", scripts)):
            for href in addresses:
                href = own_address(href, port)
                if not href:
                    continue  # another host: not this server's bytes
                a, b = get(port, href, accept="*/*"), get(port, href, gzip=True, accept="*/*")
                entry[kind] += len(a.body)
                entry[kind + "_wire"] += len(b.wire)
                entry["requests"] += 1
                entry["assets"].append({"kind": kind, "address": re.sub(r"-[0-9a-f]{8,}(?=\.)", "-<digest>", href), "status": a.status, "bytes": len(a.body), "wire": len(b.wire), "encoding": b.encoding or "identity"})
        entry["total"] = entry["html"] + entry["css"] + entry["js"]
        entry["wire"] = entry["html_wire"] + entry["css_wire"] + entry["js_wire"]
        out[key] = entry
    return out


def measure_ttfb(h, p, port, addresses, count, warm):
    """One connection, one request after another. Per page type: time to the first and to the last byte."""
    out = {}
    cpu0, all0, own0, t0 = h.tree_cpu(p.pid), h.machine_cpu(), time.process_time(), time.perf_counter()
    client = Client(port)
    try:
        for endpoint, _ in ENDPOINTS:
            urls = addresses[endpoint]
            step = max(1, len(urls) // count)  # spread over the whole list, the same requests for every implementation
            # First every address that will be measured, once and not counted: a framework that caches what it
            # rendered is then measured as a site that has been visited before, like the load runs after their warm-up.
            for n in range(min(count, len(urls)) if warm else 0):
                client.get(urls[(n * step) % len(urls)])
            first, total = [], []
            for n in range(count):
                r = client.get(urls[(n * step) % len(urls)])
                if r.status != 200:
                    raise h.Fail(f"time to first byte, {endpoint}: {urls[(n * step) % len(urls)]} answered {r.status}")
                first.append(r.first_byte_seconds * 1000)
                total.append(r.seconds * 1000)
            out[endpoint] = {
                "requests": count,
                "first_byte_ms": {"median": round(statistics.median(first), 4), "p99": round(percentile(first, 99), 4), "min": round(min(first), 4)},
                "last_byte_ms": {"median": round(statistics.median(total), 4), "p99": round(percentile(total, 99), 4), "min": round(min(total), 4)},
            }
    finally:
        client.close()
    elapsed = time.perf_counter() - t0
    used = (h.tree_cpu(p.pid) - cpu0) + (time.process_time() - own0)
    return {"pages": out, "other_cpu_cores": round(max(h.machine_cpu() - all0 - used, 0) / elapsed, 2)}


def first_page(h, impl, work, port, address):
    """Start ./run.sh and ask for one page as the very first request. Milliseconds from the start to the page's last byte."""
    db = h.fresh_db(impl, work)
    env = impl.env({"PORT": str(port), "DB": str(db)})
    log = work / f"{impl.key}-server.log"
    t0 = time.perf_counter()
    p = h.spawn(h.pinned(["./run.sh"], h.PIN["server"]), impl.dir, env, log, fresh=True)
    try:
        while True:
            try:
                sent = time.perf_counter()
                r = get(port, address)
                if r.status == 200:
                    done = time.perf_counter()
                    return {"start_to_page_ms": round((done - t0) * 1000, 2), "request_ms": round((done - sent) * 1000, 2)}
                raise h.Fail(f"{impl.id}: the first request after a start, {address}, answered {r.status}")
            except OSError:  # not listening yet
                if p.poll() is not None or time.perf_counter() - t0 > 60:
                    tail = "".join(open(log, errors="replace").readlines()[-15:])
                    raise h.Fail(f"{impl.id}: ./run.sh did not answer {address} on port {port}\n{tail}")
                time.sleep(0.0005)
    finally:
        h.stop(p)


def measure(h, app, impls, results, ctx):
    """Bytes per page, time to first byte, start to first page, and the load again without the framework's cache."""
    work, ports, opts, calm = ctx["work"], ctx["ports"], ctx["opts"], ctx["calm"]
    quick = getattr(opts, "quick", False)
    count, warm = (40, True) if quick else (200, True)
    pinned = h.PIN["wrk"] and hasattr(os, "sched_setaffinity")
    before = os.sched_getaffinity(0) if pinned else None
    for impl in impls:
        own = results[impl.id].setdefault("content", {})
        if impl.cfg.get("cannot"):
            results[impl.id]["cannot"] = impl.cfg["cannot"]
        db = h.fresh_db(impl, work)
        site = Site(db)
        pages = byte_pages(site)
        addresses = {endpoint: site.addresses(endpoint) for endpoint, _ in ENDPOINTS}
        site.close()

        h.say(f"{app.id}/{impl.id}: bytes per page, time to first byte")
        port = ports.take()
        p, _ = h.start_server(impl, db, port, work)
        try:
            own["bytes"] = measure_bytes(port, pages)

            def once():
                if pinned:
                    os.sched_setaffinity(0, h.PIN["wrk"])  # the client on the load generator's threads, never on the server's
                try:
                    return measure_ttfb(h, p, port, addresses, count, warm)
                finally:
                    if pinned:
                        os.sched_setaffinity(0, before)

            own["ttfb"] = calm.run(f"{impl.label} time to first byte", once)
        finally:
            h.stop(p)

        h.say(f"{app.id}/{impl.id}: start to first page")
        calm.wait()
        starts = [first_page(h, impl, work, ports.take(), pages["article"]) for _ in range(opts.starts)]
        own["first_page"] = {
            "address": pages["article"],
            "starts": starts,
            "median_ms": statistics.median(s["start_to_page_ms"] for s in starts),
            "request_median_ms": statistics.median(s["request_ms"] for s in starts),
        }

    sizes = {impl.id: results[impl.id].get("response_body_bytes") or {} for impl in impls}
    for impl in impls:
        if not (impl.dir / UNCACHED).exists():
            continue
        runs = {}
        for n in range(opts.runs):
            for endpoint, _ in ENDPOINTS:
                r = calm.run(f"{impl.label} {endpoint} without a cache", lambda: h.measure_load_once(impl, endpoint, work, ports, opts, sizes[impl.id], UNCACHED))
                runs.setdefault(endpoint, []).append(r)
                h.say(f"  run {n + 1}/{opts.runs} {impl.id:8} no cache  {endpoint:13} {r['requests_per_second']:>10,.0f} req/s  p50 {r['latency_ms']['p50']:.2f} ms  p99 {r['latency_ms']['p99']:.2f} ms  others {r['other_cpu_cores']:.1f} cores")
        results[impl.id]["content"]["uncached"] = {endpoint: h.summarize_load(rs) for endpoint, rs in runs.items()}
        results[impl.id].setdefault("scripts", {})[UNCACHED] = (impl.dir / UNCACHED).read_text()
    for impl in impls:  # what a server kept next to its database (a cache's own store)
        for extra in work.glob(f"{impl.key}-run.db.*"):
            extra.unlink(missing_ok=True)


# ---------------------------------------------------------------- the report


def report(app, ids, metric, chart):
    """The tables, comparisons and charts of the content site's own measures. Markdown lines; `@@chart <key>@@` places a chart."""
    impls = app["implementations"]
    if not all("content" in impls[i] for i in ids):
        return []
    names = [impls[i]["name"] for i in ids]
    own = [impls[i]["content"] for i in ids]
    endpoints = [(key, re.sub(r"^\d+\.\s*", "", label).replace("`", "")) for key, label in app.get("endpoints") or ENDPOINTS]
    L = []
    head = lambda *cells: "| " + " | ".join(cells) + " |"
    table = lambda header, rows: "\n".join([head(*header), "|" + "---|" * len(header)] + [head(*r) for r in rows])

    def best(values, texts, higher=False):
        known = [v for v in values if v is not None]
        if len(known) < 2:
            return texts
        top = max(known) if higher else min(known)
        return [f"**{t}**" if v == top else t for v, t in zip(values, texts)]

    cannot = {impls[i]["name"]: impls[i].get("cannot") for i in ids if impls[i].get("cannot")}
    if cannot:
        L.append("**Not every implementation renders every part of the pages.** " + " ".join(f"{name} leaves out: {', '.join(parts)}." for name, parts in cannot.items()) + " See the notes at the end; a page that shows less is not faster in any sense that counts.\n")

    if all("ttfb" in x for x in own):
        n = next(iter(own[0]["ttfb"]["pages"].values()))["requests"]
        L.append("### Time to first byte\n")
        chart("ttfb", "Time to first byte, per page type", f"Lower is better. One connection, one request after another, each framework in its default start: median of {n} requests per page type, from writing the request to the first byte of the answer. Each page type has its own axis.", "ms")
        L.append("@@chart ttfb@@")
        L.append(f"The harness's own client on one connection, one request after another, {n} requests per page type over the addresses the load uses, after requests that are not counted. Milliseconds from writing the request: to the first byte of the answer, median / p99, and to its last byte, median / p99. Each framework in its default start (`run.sh`). The best median of each row is bold.\n")
        rows = []
        for key, label in endpoints:
            e = [x["ttfb"]["pages"].get(key) for x in own]
            first = [x["first_byte_ms"]["median"] if x else None for x in e]
            last = [x["last_byte_ms"]["median"] if x else None for x in e]
            metric(f"time to first byte, {label}", first, False, "time to first byte", [f"{v:.2f} ms" if v is not None else "not measured" for v in first], headline=key == "article", unit="ms", chart_key="ttfb", panel=label)
            metric(f"time to the last byte, {label}", last, False, "time to the last byte", [f"{v:.2f} ms" if v is not None else "not measured" for v in last], unit="ms")
            rows.append([f"`{label}`: first byte"] + best(first, [f"{x['first_byte_ms']['median']:.2f} / {x['first_byte_ms']['p99']:.2f}" if x else "–" for x in e]))
            rows.append([f"`{label}`: last byte"] + best(last, [f"{x['last_byte_ms']['median']:.2f} / {x['last_byte_ms']['p99']:.2f}" if x else "–" for x in e]))
        L.append(table(["Milliseconds, median / p99"] + names, rows) + "\n")

    if all("bytes" in x for x in own):
        L.append("### Bytes per page\n")
        chart("bytes", "Bytes per page over the wire", "Lower is better. The HTML and every stylesheet and script the page asks a browser to load, each fetched once by a client that offers gzip: the bytes of the bodies as they crossed the socket.", "KB")
        L.append("@@chart bytes@@")
        L.append("For one page of each type: the HTML, every stylesheet it links and every script a browser would fetch for it (`<script src>`, `<link rel=\"modulepreload\">`, the modules of an inline import map), each fetched once. HTML, CSS and JavaScript are the bytes as the browser uses them; \"over the wire\" is what the bodies took when the client offered gzip, so it is smaller only where the framework compresses by itself. Response headers are not counted.\n")
        rows = []
        for key, label in endpoints:
            e = [x["bytes"].get(key) for x in own]
            wire = [x["wire"] / 1000 if x else None for x in e]
            html = [x["html"] / 1000 if x else None for x in e]
            metric(f"bytes over the wire, {label}", wire, False, "bytes per page", [f"{v:.1f} KB" if v is not None else "not measured" for v in wire], headline=key == "article", unit="KB", chart_key="bytes", panel=label, notes=[f"{x['requests']} requests" if x and x["requests"] > 2 else None for x in e])
            metric(f"bytes of HTML, {label}", html, False, "bytes of HTML", [f"{v:.1f} KB" if v is not None else "not measured" for v in html], unit="KB")
            rows.append([f"`{label}`: HTML"] + best(html, [f"{x['html']:,}" if x else "–" for x in e]))
            rows.append([f"`{label}`: CSS"] + [f"{x['css']:,}" if x else "–" for x in e])
            rows.append([f"`{label}`: JavaScript"] + [f"{x['js']:,}" if x else "–" for x in e])
            rows.append([f"`{label}`: requests"] + [str(x["requests"]) if x else "–" for x in e])
            rows.append([f"`{label}`: over the wire, gzip offered"] + best(wire, [f"{x['wire']:,}" + (f" (HTML as {x['html_encoding']})" if x["html_encoding"] != "identity" else "") if x else "–" for x in e]))
        L.append(table(["Bytes"] + names, rows) + "\n")

    if all("first_page" in x for x in own):
        f = [x["first_page"] for x in own]
        n = len(f[0]["starts"])
        L.append("### From a start to the first page\n")
        chart("firstpage", "From a start to the first page", f"Lower is better. From starting the server to the last byte of an article page asked for as its very first request: median of {n} starts, the thin line from the fastest to the slowest.", "ms")
        L.append("@@chart firstpage@@")
        L.append(f"From starting `./run.sh` on a new process to the last byte of `GET {f[0]['address']}`, sent as the very first request it gets: median of {n} starts. The second row is that first request alone, and the third how many times longer it took than the same page in the time-to-first-byte run (a warm server).\n")
        values = [x["median_ms"] for x in f]
        each = [[s["start_to_page_ms"] for s in x["starts"]] for x in f]
        metric("start to the first page", values, False, "start to the first page", [f"{v:.1f} ms" for v in values], headline=True, unit="ms", chart_key="firstpage", low=[min(x) for x in each], high=[max(x) for x in each])
        rows = [[f"Start to the first page (median of {n})"] + best(values, [f"{v:.1f} ms" for v in values])]
        cold = [x["request_median_ms"] for x in f]
        rows.append(["The first request alone"] + best(cold, [f"{v:.2f} ms" for v in cold]))
        if all("ttfb" in x for x in own):
            warm = [x["ttfb"]["pages"]["article"]["last_byte_ms"]["median"] for x in own]
            rows.append(["The first request against a warm one"] + [f"{c / w:,.0f}×" if w else "–" for c, w in zip(cold, warm)])
        L.append(table([""] + names, rows) + "\n")

    if any("uncached" in x for x in own) and all("load" in impls[i] for i in ids):
        with_cache = [impls[i]["name"] for i in ids if "uncached" in impls[i]["content"]]
        L.append("### Without a cache\n")
        chart("uncached", "Pages per second without a cache", "Higher is better. Every framework on all the cores it was given, rendering every page on every request: a framework whose default start caches rendered fragments is started with that cache off. Each page type has its own axis.", "req/s")
        L.append("@@chart uncached@@")
        L.append(f"The tables above are each framework's production default, and for {' and '.join(with_cache)} that default caches rendered fragments. Here every page is rendered on every request: {' and '.join(with_cache)} started with `{UNCACHED}` (all cores, the cache switched off), the others with the same runs as in the all-cores table above, because they have no such cache. Requests per second, median with the lowest and highest run in brackets.\n")
        rows = []
        for key, label in endpoints:
            e = []
            for i in ids:
                load = impls[i]["load"]
                e.append(impls[i]["content"].get("uncached", {}).get(key) or (load.get("all cores") or load["default"]).get(key))
            values = [x["requests_per_second"] if x else None for x in e]
            lows = [min(r["requests_per_second"] for r in x["runs"]) if x else None for x in e]
            highs = [max(r["requests_per_second"] for r in x["runs"]) if x else None for x in e]
            metric(f"requests per second without a cache, {label}", values, True, "requests per second without a cache", [f"{v:,.0f}" if v is not None else "not measured" for v in values], unit="req/s", chart_key="uncached", panel=label, low=lows, high=highs)
            rows.append([f"`{label}`"] + best(values, [f"{x['requests_per_second']:,.0f} ({lo:,.0f}–{hi:,.0f})" if x else "–" for x, lo, hi in zip(e, lows, highs)], higher=True))
        L.append(table(["Page type"] + names, rows) + "\n")
    return L
