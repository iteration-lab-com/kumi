"""The content site's part of the harness (apps/content/app.py): the normalised form of a page, what the database
says a page must show, the HTTP client, the load script's word lists, and the report of the app's own measures."""

import gzip
import http.server
import re
import sqlite3
import subprocess
import sys
import tempfile
import threading
import unittest
from pathlib import Path

import fixture
import charts
import report

APP = fixture.COMPARE / "apps" / "content"
content = report.app_module("content")


def database(folder):
    """The seeded database, as the harness makes it."""
    db = Path(folder) / "content.db"
    con = sqlite3.connect(db)
    con.executescript((APP / "schema.sql").read_text())
    con.executescript(subprocess.run([sys.executable, str(APP / "gen_seed.py")], capture_output=True, check=True, text=True).stdout)
    con.close()
    return db


PAGE = """<!DOCTYPE html>
<html lang="en"><head><meta charset="UTF-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title> R&amp;D
  &lt;notes&gt; | Field Notes</title>
<link rel="stylesheet" href="/a.css"><link rel="stylesheet" href="/b.css"><link rel="modulepreload" href="/m.js">
<script type="importmap">{"imports": {"app": "/app.js", "m": "/m.js"}}</script><script src="/s.js"></script>
<style>p { color: red }</style></head>
<body><header><a href="/">Field Notes</a><nav><a href="/tags/design">Design</a>
<a href="/tags/economics">Economics</a></nav>
<form action="/search" method="get"><input type="hidden" name="utf8" value="x"><input name="q"><button type="submit"> Search </button></form></header>
<main><!-- a comment --><h1>Title &#38; more</h1><p class="meta">Ada Archer · <time>2026-09-22</time></p>
<ul><li><a href="/tags/design">
  Design </a></li><li><a href="/tags/glass">Glass</a></li></ul>
<p>One &lt;b&gt; <em>two</em></p><p>Three</p><script>var hidden = 1</script>
<nav><a href="/tags/design?page=1" rel="prev">Newer</a>
<span>Page 2 of 8</span> <a href="/tags/design?page=3">Older</a></nav></main>
<footer><div>The end.</div></footer></body></html>"""


class Normalised(unittest.TestCase):
    def test_what_a_page_shows(self):
        page = content.Page(PAGE)
        self.assertEqual(page.title, "R&D <notes> | Field Notes")
        self.assertEqual(page.header, "[Field Notes](/) [Design](/tags/design) [Economics](/tags/economics) Search")
        # A link is [text](address); block elements separate, inline ones do not; ?page=1 is the page without it.
        self.assertEqual(page.main, "Title & more Ada Archer · 2026-09-22 [Design](/tags/design) [Glass](/tags/glass) One <b> two Three [Newer](/tags/design) Page 2 of 8 [Older](/tags/design?page=3)")
        self.assertEqual(page.footer, "The end.")
        self.assertEqual(page.paragraphs, ["Ada Archer · 2026-09-22", "One <b> two", "Three"])
        self.assertEqual((page.doctype.lower(), page.lang, page.charset, page.viewport), ("doctype html", "en", "utf-8", "width=device-width,initial-scale=1"))

    def test_what_a_page_asks_a_browser_to_load(self):
        styles, scripts = content.Page(PAGE).assets()
        self.assertEqual(styles, ["/a.css", "/b.css"])
        self.assertEqual(scripts, ["/m.js", "/app.js", "/s.js"])  # each once: the preloaded module is also in the import map

    def test_an_asset_is_the_servers_own_from_the_root_or_with_its_own_origin(self):
        self.assertEqual(content.own_address("/build/assets/site-1a2b.css", 18550), "/build/assets/site-1a2b.css")
        self.assertEqual(content.own_address("http://127.0.0.1:18550/build/assets/site-1a2b.css", 18550), "/build/assets/site-1a2b.css")
        for elsewhere in ("http://127.0.0.1:18551/site.css", "https://cdn.example/site.css", "//cdn.example/site.css", "site.css"):
            self.assertIsNone(content.own_address(elsewhere, 18550), elsewhere)

    def test_the_search_form(self):
        (form,) = content.Page(PAGE).forms
        self.assertEqual((form["attrs"]["action"], form["attrs"]["method"]), ("/search", "get"))
        self.assertEqual([i.get("name") for i in form["inputs"]], ["utf8", "q"])
        self.assertEqual(form["buttons"], ["Search"])

    def test_inline_elements_do_not_separate_and_blocks_do(self):
        self.assertEqual(content.Page("<main><span>a</span><span>b</span><div>c</div><div>d</div></main>").main, "ab c d")
        self.assertIsNone(content.Page("<p>no main</p>").main)

    def test_addresses(self):
        for href, want in (("/?page=1", "/"), ("/tags/x?page=1", "/tags/x"), ("/tags/x?page=12", "/tags/x?page=12"), ("/?page=1&a=b", "/?a=b"), ("/?a=b&page=1", "/?a=b"), ("/x", "/x")):
            self.assertEqual(content.link_address(href), want, href)

    def test_a_difference_is_shown_where_it_is(self):
        text = content.difference("x" * 80 + "abc", "x" * 80 + "abd")
        self.assertIn("character 82", text)
        self.assertIn("missing", content.difference(None, "abc"))


class Expected(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.TemporaryDirectory()
        cls.db = database(cls.tmp.name)
        cls.site = content.Site(cls.db)

    @classmethod
    def tearDownClass(cls):
        cls.site.close()
        cls.tmp.cleanup()

    def test_the_listing(self):
        first = self.site.home(1)
        self.assertEqual(first["title"], "Field Notes")
        self.assertTrue(first["main"].startswith("Latest articles [Young ferry notes, part 2000](/articles/young-ferry-notes-2000) Ada Archer · 2026-12-13 "), first["main"][:120])
        self.assertTrue(first["main"].endswith(" Page 1 of 100 [Older](/?page=2)"))
        self.assertEqual(first["main"].count("](/articles/"), 20)
        self.assertEqual(first["main"].count("](/tags/"), 60)
        second = self.site.home(2)
        self.assertEqual(second["title"], "Field Notes, page 2")
        self.assertTrue(second["main"].endswith(" [Newer](/) Page 2 of 100 [Older](/?page=3)"))
        self.assertTrue(self.site.home(100)["main"].endswith(" [Newer](/?page=99) Page 100 of 100"))

    def test_a_card(self):
        card = self.site.card(1)
        self.assertTrue(card.startswith("[Brisk meadow notes, part 1](/articles/brisk-meadow-notes-1) Dan Archer · 2026-09-21 "), card[:100])
        self.assertTrue(card.endswith(" [History](/tags/history) [Urbanism](/tags/urbanism) [Islands](/tags/islands)"), card[-90:])
        without = content.Site(self.db, ["card_tags"])
        self.assertNotIn("](/tags/", without.card(1))
        without.close()

    def test_an_article(self):
        page = self.site.article(self.site.slug(97))
        self.assertEqual(page["title"], 'Tidy R&D <notes> "part 97" | Field Notes')
        self.assertEqual(len(page["paragraphs"]), 14)
        self.assertTrue(page["paragraphs"][0].startswith('Costs & benefits: 3 < 5 > 2, as "they" say. '))
        self.assertIn(" More by ", page["main"])
        self.assertEqual(page["main"].count("](/articles/"), 5)
        self.assertNotIn(self.site.slug(97) + ")", page["main"])

    def test_a_tag_and_a_search(self):
        tag = self.site.tag("architecture", 8)
        self.assertEqual(tag["title"], "Architecture | Field Notes")
        self.assertTrue(tag["main"].startswith("Architecture 150 articles ["))
        self.assertEqual(tag["main"].count("](/articles/"), 10)
        self.assertTrue(tag["main"].endswith(" [Newer](/tags/architecture?page=7) Page 8 of 8"))
        found = self.site.search("tidy r")
        self.assertTrue(found["main"].startswith('Search: tidy r [Tidy R&D <notes> "part 97"](/articles/tidy-compass-notes-97) '), found["main"][:90])
        self.assertEqual(self.site.search("zzz"), {"title": "Search: zzz | Field Notes", "main": "Search: zzz No articles."})
        self.assertEqual(self.site.search("z")["main"].count("](/articles/"), 20)

    def test_the_addresses_that_are_loaded(self):
        counts = {endpoint: len(self.site.addresses(endpoint)) for endpoint, _ in content.ENDPOINTS}
        self.assertEqual(counts, {"home": 100, "article": 2000, "tag": 320, "search": 26})
        for endpoint, _ in content.ENDPOINTS:
            for address in (self.site.addresses(endpoint)[0], self.site.addresses(endpoint)[-1]):
                self.assertIn("main", self.site.expected(address), address)
        self.assertEqual(self.site.addresses("search")[:2], ["/search?q=amb", "/search?q=bri"])
        required = content.required_bytes(self.db)
        self.assertEqual(set(required), {"home", "article", "tag", "search"})
        self.assertGreater(required["article"], 5000)

    def test_the_load_script_has_the_words_of_the_seed(self):
        lua, seed = (APP / "load.lua").read_text(), (APP / "gen_seed.py").read_text()
        words = lambda text, name: " ".join(re.search(rf'{name} = \(?\s*((?:"[^"]*"\s*)+)', text).group(1).replace('"', " ").split())
        for name in ("ADJECTIVES", "NOUNS", "TAG_NAMES"):
            self.assertEqual(words(lua.replace("local ", ""), name), words(seed, name), name)
        self.assertEqual(self.site.slug(1000), "mellow-quarry-notes-1000")  # adjectives[n % 26], nouns[n % 23], as load.lua builds it


class Quiet(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def do_GET(self):
        body = ("page " + self.path).encode() * 50
        if self.path == "/chunked":
            self.send_response(200)
            self.send_header("Transfer-Encoding", "chunked")
            self.end_headers()
            for part in (body[:100], body[100:]):
                self.wfile.write(f"{len(part):x}\r\n".encode() + part + b"\r\n")
            self.wfile.write(b"0\r\n\r\n")
            return
        packed = "gzip" in (self.headers.get("Accept-Encoding") or "") and self.path == "/packed"
        sent = gzip.compress(body) if packed else body
        self.send_response(404 if self.path == "/missing" else 200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(sent)))
        if packed:
            self.send_header("Content-Encoding", "gzip")
        if self.path == "/close":
            self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(sent)


class Client(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Quiet)
        cls.port = cls.server.server_address[1]
        threading.Thread(target=cls.server.serve_forever, daemon=True).start()

    @classmethod
    def tearDownClass(cls):
        cls.server.shutdown()
        cls.server.server_close()

    def test_one_connection_many_answers(self):
        client = content.Client(self.port)
        try:
            for path in ("/a", "/chunked", "/b", "/close", "/c", "/missing"):
                r = client.get(path)
                self.assertEqual((r.status, r.body), (404 if path == "/missing" else 200, ("page " + path).encode() * 50), path)
                self.assertTrue(0 < r.first_byte_seconds <= r.seconds)
        finally:
            client.close()

    def test_bytes_over_the_wire_and_as_the_browser_uses_them(self):
        plain, packed = content.get(self.port, "/packed"), content.get(self.port, "/packed", gzip=True)
        self.assertEqual(plain.body, packed.body)
        self.assertEqual((plain.encoding, packed.encoding), ("", "gzip"))
        self.assertLess(len(packed.wire), len(plain.wire))
        self.assertEqual(plain.content_type, "text/html; charset=utf-8")


def measured(key, slower=1.0):
    """What app.measure records for one implementation, with round numbers."""
    pages = {p: {"address": "/" + p, "html": int(9000 * slower), "html_wire": int(9000 * slower), "html_encoding": "identity", "requests": 2, "css": 2661, "css_wire": 2661, "js": 0, "js_wire": 0, "assets": [], "total": int(9000 * slower) + 2661, "wire": int(9000 * slower) + 2661} for p, _ in content.ENDPOINTS}
    time = lambda ms: {"median": ms * slower, "p99": ms * slower * 3, "min": ms * slower / 2}
    own = {
        "bytes": pages,
        "ttfb": {"pages": {p: {"requests": 200, "first_byte_ms": time(0.2), "last_byte_ms": time(0.25)} for p, _ in content.ENDPOINTS}, "other_cpu_cores": 0.1, "disturbed": False},
        "first_page": {"address": "/articles/x", "starts": [{"start_to_page_ms": 10 * slower * f, "request_ms": slower * f} for f in (0.9, 1.0, 1.3)], "median_ms": 10 * slower, "request_median_ms": slower},
    }
    if key == "rails":
        own["bytes"]["home"].update(js=120000, js_wire=120000, requests=9, total=131661, wire=131661)
        own["uncached"] = {p: {"requests_per_second": 500.0, "latency_ms": {"p50": 1, "p99": 9}, "runs": [{"requests_per_second": v} for v in (450.0, 500.0, 520.0)]} for p, _ in content.ENDPOINTS}
    return own


class Report(unittest.TestCase):
    def doc(self):
        doc = fixture.results()
        app = doc["apps"].pop("invoices")
        app["title"] = content.TITLE
        app["endpoints"] = [list(e) for e in content.ENDPOINTS]
        for n, (key, impl) in enumerate(app["implementations"].items()):
            for setup in impl["load"].values():
                for (endpoint, _), old in zip(content.ENDPOINTS, list(setup)):
                    setup[endpoint] = setup.pop(old)
                for old in [k for k in setup if k not in dict(content.ENDPOINTS)]:
                    del setup[old]
            impl["content"] = measured(key, 1.0 + n)
        doc["apps"]["content"] = app
        return report.normalize(doc, "made-up.json")

    def test_the_apps_own_measures_are_reported_compared_and_charted(self):
        rep = report.app_report(self.doc(), "content")
        text = "\n".join(rep["lines"])
        for heading in ("### Time to first byte", "### Bytes per page", "### From a start to the first page", "### Without a cache"):
            self.assertIn(heading, text)
        for key in ("ttfb", "bytes", "firstpage", "uncached", "requests"):
            self.assertIn(key, rep["charts"], key)
            self.assertIn(f"@@chart {key}@@", rep["lines"])
            for theme in report.THEMES:
                self.assertTrue(charts.render(rep["charts"][key], theme).startswith("<svg"), key)
        labels = {m["label"]: m for m in rep["metrics"]}
        self.assertEqual(labels["time to first byte, GET /articles/:slug"]["values"]["kumi"], 0.2)
        self.assertFalse(labels["time to first byte, GET /articles/:slug"]["higher"])
        self.assertEqual(labels["bytes over the wire, GET /?page=N"]["values"]["rails"], 131.661)
        self.assertEqual(labels["start to the first page"]["values"]["kumi"], 10)
        # Without a cache: the framework that has one stands with its uncached runs, the others with their all-cores or default runs.
        uncached = labels["requests per second without a cache, GET /?page=N"]["values"]
        self.assertEqual(uncached["rails"], 500.0)
        self.assertEqual(uncached["kumi"], labels["requests per second, 1. GET /?page=N (all cores)"]["values"]["kumi"])
        self.assertIn("Rails started with `run-uncached.sh`", text)
        groups = {m["group"] for m in rep["metrics"] if m["compared"]}
        self.assertLessEqual({"time to first byte", "bytes per page", "start to the first page", "requests per second without a cache"}, groups)
        self.assertIn("| `GET /?page=N`: JavaScript | 0 | 0 | 0 | 120,000 |", text)

    def test_nothing_is_reported_before_it_is_measured(self):
        doc = self.doc()
        for impl in doc["apps"]["content"]["implementations"].values():
            del impl["content"]
        self.assertNotIn("### Time to first byte", "\n".join(report.app_report(doc, "content")["lines"]))

    def test_an_implementation_that_leaves_something_out_is_named(self):
        doc = self.doc()
        doc["apps"]["content"]["implementations"]["express"]["cannot"] = ["card_tags"]
        text = "\n".join(report.app_report(doc, "content")["lines"])
        self.assertIn("Express (Node) leaves out: card_tags.", text)

    def test_the_pages_render_with_the_app_in_a_results_file(self):
        files, _ = report.build([self.doc()])
        self.assertIn("content.md", files)
        self.assertIn("charts/content-ttfb-light.svg", files)
        self.assertIn("What this app measures", files["content.md"])


if __name__ == "__main__":
    unittest.main()
