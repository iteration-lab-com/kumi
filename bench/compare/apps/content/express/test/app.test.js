// The fourteen tests of bench/compare/apps/content/SPEC.md, each on a fresh database with its own rows.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { test } = require("node:test");
const request = require("supertest");
const { createApp } = require("../src/app");
const { open } = require("../src/db");

const SCHEMA = fs.readFileSync(path.join(__dirname, "..", "..", "schema.sql"), "utf8");
const CSS = fs.readFileSync(path.join(__dirname, "..", "..", "site.css"), "utf8");
const HOUR = 3_600_000;
const T0 = 1_790_000_000_000;

/**
 * 3 authors, 4 tags, 30 articles with three tags each. Articles 1 to 24 are "Amber notes, part N",
 * 25 to 29 "Brisk notes, part N", and article 30 has a title and a first paragraph that must be escaped.
 * Author of article N: (N - 1) % 3 + 1. Tags of article N: (N + k) % 4 + 1 for k = 0, 1, 2.
 */
function seed(db) {
  db.exec(`INSERT INTO authors (id, name, bio) VALUES
    (1, 'Ada Archer', 'Writes about maps & bridges.'), (2, 'Ben Brook', 'Rides to work.'), (3, 'Cleo Castell', 'Draws plans.')`);
  db.exec(`INSERT INTO tags (id, slug, name) VALUES
    (1, 'architecture', 'Architecture'), (2, 'bicycles', 'Bicycles'), (3, 'cartography', 'Cartography'), (4, 'design', 'Design')`);
  const article = db.prepare(
    "INSERT INTO articles (id, slug, author_id, title, title_key, summary, body, published_ms) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
  );
  const tag = db.prepare("INSERT INTO article_tags (tag_id, article_id) VALUES (?, ?)");
  for (let n = 1; n <= 30; n++) {
    const title = n === 30 ? 'Brisk R&D <notes> "part 30"' : `${n <= 24 ? "Amber" : "Brisk"} notes, part ${n}`;
    const body =
      n === 30
        ? 'Costs & benefits: 3 < 5 > 2, as "they" say.\n\nSecond paragraph.'
        : `First paragraph of note ${n}.\n\nSecond paragraph.\n\nThird paragraph.`;
    article.run(n, `note-${n}`, ((n - 1) % 3) + 1, title, title.toLowerCase(), `Summary of note ${n}.`, body, T0 + n * HOUR);
    for (const k of [0, 1, 2]) tag.run(((n + k) % 4) + 1, n);
  }
}

function setup() {
  const db = open(":memory:");
  db.exec(SCHEMA);
  seed(db);
  const app = createApp(db);
  return {
    get: (url) => request(app).get(url).set("Accept", "text/html"),
    async page(url) {
      const res = await request(app).get(url).set("Accept", "text/html");
      assert.equal(res.status, 200, url);
      return res.text;
    },
  };
}

/** The slugs of the cards on a page, in the order they appear. */
const cards = (page) => [...page.matchAll(/<h2><a href="\/articles\/([^"]+)">/g)].map((m) => m[1]);
const notes = (numbers) => numbers.map((n) => `note-${n}`);
const range = (from, to) => Array.from({ length: from - to + 1 }, (_, i) => from - i);
const has = (page, text) => assert.ok(page.includes(text), `the page should contain ${text}`);
const lacks = (page, text) => assert.ok(!page.includes(text), `the page should not contain ${text}`);

test("ping answers", async () => {
  const res = await setup().get("/ping");
  assert.equal(res.status, 200);
  assert.equal(res.text, '{"ok":true}');
});

test("the first page lists the 20 newest articles in order, each with its author, date, summary and link", async () => {
  const page = await setup().page("/");
  assert.deepEqual(cards(page), notes(range(30, 11)));
  has(
    page,
    '<h2><a href="/articles/note-29">Brisk notes, part 29</a></h2>\n<p class="meta">Ben Brook · 2026-09-22</p>\n<p>Summary of note 29.</p>',
  );
  has(page, '<h2><a href="/articles/note-11">Amber notes, part 11</a></h2>\n<p class="meta">Ben Brook · 2026-09-22</p>');
});

test("the second page lists the next ones; Newer and Older point to the right pages and the first page has no Newer", async () => {
  const t = setup();
  const second = await t.page("/?page=2");
  assert.deepEqual(cards(second), notes(range(10, 1)));
  has(second, '<a href="/?page=1" rel="prev">Newer</a>\n<span class="count">Page 2 of 2</span>');
  lacks(second, "Older");
  const first = await t.page("/");
  has(first, '<span class="count">Page 1 of 2</span>\n<a href="/?page=2" rel="next">Older</a>');
  lacks(first, "Newer");
});

test("a page past the last, page 0 and page=abc are each 404", async () => {
  const t = setup();
  for (const url of ["/?page=3", "/?page=0", "/?page=abc"]) assert.equal((await t.get(url)).status, 404, url);
});

test("a card shows the article's three tags as links in order of tag id", async () => {
  const page = await setup().page("/");
  has(
    page,
    '<p>Summary of note 29.</p>\n<ul class="tags">\n<li><a href="/tags/bicycles">Bicycles</a></li>\n<li><a href="/tags/cartography">Cartography</a></li>\n<li><a href="/tags/design">Design</a></li>\n</ul>',
  );
  has(
    page,
    '<p>Summary of note 28.</p>\n<ul class="tags">\n<li><a href="/tags/architecture">Architecture</a></li>\n<li><a href="/tags/bicycles">Bicycles</a></li>\n<li><a href="/tags/cartography">Cartography</a></li>\n</ul>',
  );
});

test("the article page has the title, author, date, tags and bio", async () => {
  const page = await setup().page("/articles/note-28");
  has(page, '<h1>Brisk notes, part 28</h1>\n<p class="meta">Ada Archer · 2026-09-22</p>');
  has(
    page,
    '<ul class="tags">\n<li><a href="/tags/architecture">Architecture</a></li>\n<li><a href="/tags/bicycles">Bicycles</a></li>\n<li><a href="/tags/cartography">Cartography</a></li>\n</ul>',
  );
  has(page, '<aside class="bio">\n<strong>Ada Archer</strong>\n<p>Writes about maps &amp; bridges.</p>\n</aside>');
});

test("the article page renders each paragraph of the body in its own p", async () => {
  const page = await setup().page("/articles/note-28");
  has(page, "</ul>\n<p>First paragraph of note 28.</p>\n<p>Second paragraph.</p>\n<p>Third paragraph.</p>\n</article>");
});

test("a title and a paragraph with <, & and a quote are escaped, on the article page and on a card", async () => {
  const t = setup();
  const article = await t.page("/articles/note-30");
  has(article, "<h1>Brisk R&amp;D &lt;notes&gt; &#34;part 30&#34;</h1>");
  has(article, "<title>Brisk R&amp;D &lt;notes&gt; &#34;part 30&#34; | Field Notes</title>");
  has(article, "<p>Costs &amp; benefits: 3 &lt; 5 &gt; 2, as &#34;they&#34; say.</p>");
  const home = await t.page("/");
  has(home, '<h2><a href="/articles/note-30">Brisk R&amp;D &lt;notes&gt; &#34;part 30&#34;</a></h2>');
  lacks(home + article, "<notes>");
});

test("More by lists at most five other articles of the same author, newest first, and never the article itself", async () => {
  const t = setup();
  const more = (await t.page("/articles/note-28")).split("<h2>More by Ada Archer</h2>")[1];
  assert.deepEqual(
    [...more.matchAll(/<li><a href="\/articles\/([^"]+)">/g)].map((m) => m[1]),
    notes([25, 22, 19, 16, 13]),
  );
  has(more, '<li><a href="/articles/note-25">Brisk notes, part 25</a></li>');
  const newest = (await t.page("/articles/note-30")).split("<h2>More by Cleo Castell</h2>")[1];
  assert.equal(newest.match(/<li>/g).length, 5);
  lacks(newest, "note-30");
});

test("an article that does not exist is 404, in the layout", async () => {
  const res = await setup().get("/articles/note-31");
  assert.equal(res.status, 404);
  const page = res.text;
  has(page, "<title>Not found | Field Notes</title>");
  has(page, '<a class="site-name" href="/">Field Notes</a>');
  has(page, '<footer class="site-footer">');
});

test("the tag page lists only that tag's articles, newest first, with their count; its second page continues; an unknown tag is 404", async () => {
  const t = setup();
  const tagged = range(30, 1).filter((n) => [0, 1, 2].some((k) => (n + k) % 4 === 0));
  assert.equal(tagged.length, 22);
  const first = await t.page("/tags/architecture");
  has(first, '<h1>Architecture</h1>\n<p class="meta">22 articles</p>');
  assert.deepEqual(cards(first), notes(tagged.slice(0, 20)));
  has(first, '<span class="count">Page 1 of 2</span>\n<a href="/tags/architecture?page=2" rel="next">Older</a>');
  const second = await t.page("/tags/architecture?page=2");
  assert.deepEqual(cards(second), notes(tagged.slice(20)));
  has(second, '<a href="/tags/architecture?page=1" rel="prev">Newer</a>');
  assert.equal((await t.get("/tags/zoology")).status, 404);
  assert.equal((await t.get("/tags/architecture?page=3")).status, 404);
});

test("the search finds titles by prefix whatever the case of q, in order of title, at most 20", async () => {
  const t = setup();
  const page = await t.page("/search?q=AMBer%20n");
  has(page, "<h1>Search: amber n</h1>");
  // In order of title, which is the order of the text: part 1, part 10, part 11 ... and no more than 20 of the 24.
  assert.deepEqual(cards(page), notes([1, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 2, 20, 21, 22, 23, 24, 3, 4, 5]));
  assert.equal(cards(await t.page("/search?q=bri")).length, 6);
});

test("a search with no match says No articles.; a missing q, an empty one and one with % in it are each 422", async () => {
  const t = setup();
  has(await t.page("/search?q=zonal"), '<h1>Search: zonal</h1>\n<p class="empty">No articles.</p>');
  for (const url of ["/search", "/search?q=", "/search?q=%20%20", "/search?q=amb%25"]) {
    const res = await t.get(url);
    assert.equal(res.status, 422, url);
    has(res.text, "<title>Invalid | Field Notes</title>");
  }
});

test("every kind of page has the header with its five links and the search form, the footer, the stylesheet link and its own title", async () => {
  const t = setup();
  const titles = {
    "/": "Field Notes",
    "/?page=2": "Field Notes, page 2",
    "/articles/note-28": "Brisk notes, part 28 | Field Notes",
    "/tags/design": "Design | Field Notes",
    "/search?q=amb": "Search: amb | Field Notes",
  };
  for (const [url, title] of Object.entries(titles)) {
    const page = await t.page(url);
    has(page, `<title>${title}</title>`);
    has(page, '<link rel="stylesheet" href="/site.css">');
    has(page, '<a class="site-name" href="/">Field Notes</a>');
    for (const tag of ["Architecture", "Bicycles", "Cartography", "Design", "Economics"]) {
      has(page, `<a href="/tags/${tag.toLowerCase()}">${tag}</a>`);
    }
    has(page, '<form action="/search" method="get"><input type="text" name="q" aria-label="Search articles"> <button>Search</button></form>');
    has(page, "Field Notes: a made-up site for measuring web frameworks.");
  }
  // The stylesheet the pages link is the shared one, unchanged.
  assert.equal(await t.page("/site.css"), CSS);
});
