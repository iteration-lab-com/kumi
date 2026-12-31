// The fourteen tests of bench/compare/apps/content/SPEC.md, each on a fresh database with its own rows.
// A request goes the way Next.js sends it: through proxy.ts, which decides the status, then to the page
// of its address, called as a function and rendered to HTML inside the root layout.
import fs from "node:fs";
import path from "node:path";
import type { Metadata } from "next";
import { isRewrite } from "next/experimental/testing/server";
import { NextRequest } from "next/server";
import type { ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { expect, test, vi } from "vitest";
import ArticlePage, { generateMetadata as articleMetadata } from "@/app/articles/[slug]/page";
import RootLayout, { metadata as siteMetadata } from "@/app/layout";
import NotFound, { metadata as notFoundMetadata } from "@/app/not-found";
import Home, { generateMetadata as homeMetadata } from "@/app/page";
import { GET as ping } from "@/app/ping/route";
import InvalidSearch, { metadata as invalidMetadata } from "@/app/search/invalid/page";
import SearchPage, { generateMetadata as searchMetadata } from "@/app/search/page";
import TagPage, { generateMetadata as tagMetadata } from "@/app/tags/[slug]/page";
import { open, type Db } from "@/lib/db";
import { setDatabase } from "@/lib/site";
import { proxy } from "@/proxy";

const SCHEMA = fs.readFileSync(path.join(__dirname, "..", "..", "schema.sql"), "utf8");
const HOUR = 3_600_000;
const T0 = 1_790_000_000_000;

/**
 * 3 authors, 4 tags, 30 articles with three tags each. Articles 1 to 24 are "Amber notes, part N",
 * 25 to 29 "Brisk notes, part N", and article 30 has a title and a first paragraph that must be escaped.
 * Author of article N: (N - 1) % 3 + 1. Tags of article N: (N + k) % 4 + 1 for k = 0, 1, 2.
 */
function seed(db: Db) {
  db.exec(`INSERT INTO authors (id, name, bio) VALUES
    (1, 'Ada Archer', 'Writes about maps & bridges.'), (2, 'Ben Brook', 'Rides to work.'), (3, 'Cleo Castell', 'Draws plans.')`);
  db.exec(`INSERT INTO tags (id, slug, name) VALUES
    (1, 'architecture', 'Architecture'), (2, 'bicycles', 'Bicycles'), (3, 'cartography', 'Cartography'), (4, 'design', 'Design')`);
  const article = db.prepare("INSERT INTO articles (id, slug, author_id, title, title_key, summary, body, published_ms) VALUES (?, ?, ?, ?, ?, ?, ?, ?)");
  const tag = db.prepare("INSERT INTO article_tags (tag_id, article_id) VALUES (?, ?)");
  for (let n = 1; n <= 30; n++) {
    const title = n === 30 ? 'Brisk R&D <notes> "part 30"' : `${n <= 24 ? "Amber" : "Brisk"} notes, part ${n}`;
    const body = n === 30 ? 'Costs & benefits: 3 < 5 > 2, as "they" say.\n\nSecond paragraph.' : `First paragraph of note ${n}.\n\nSecond paragraph.\n\nThird paragraph.`;
    article.run(n, `note-${n}`, ((n - 1) % 3) + 1, title, title.toLowerCase(), `Summary of note ${n}.`, body, T0 + n * HOUR);
    for (const k of [0, 1, 2]) tag.run(((n + k) % 4) + 1, n);
  }
}

type Props = { params: Promise<{ slug: string }>; searchParams: Promise<Record<string, string>> };
type Route = [RegExp, (props: Props) => Promise<ReactNode>, (props: Props) => Promise<Metadata>];
// The pages by address, which Next.js reads from the folders of app/.
const ROUTES: Route[] = [
  [/^\/$/, Home, homeMetadata],
  [/^\/articles\/([^/]+)$/, ArticlePage, articleMetadata],
  [/^\/tags\/([^/]+)$/, TagPage, tagMetadata],
  [/^\/search$/, SearchPage, searchMetadata],
];

/** The <title> Next.js writes: the page's own title in the layout's template, or the layout's default. */
function titleOf({ title }: Metadata) {
  const site = siteMetadata.title as { default: string; template: string };
  if (typeof title === "string") return site.template.replace("%s", title);
  return title && "absolute" in title ? title.absolute : site.default;
}

const shown = (status: number, metadata: Metadata, page: ReactNode) => ({ status, title: titleOf(metadata), html: renderToStaticMarkup(<RootLayout params={Promise.resolve({})}>{page}</RootLayout>) });

function setup() {
  const db = open(":memory:");
  db.exec(SCHEMA);
  seed(db);
  setDatabase(db);
  // proxy.ts asks the server for the page of an invalid search; here that is the component.
  vi.stubGlobal("fetch", async () => new Response("", { headers: { "content-type": "text/html; charset=utf-8" } }));
  const get = async (url: string) => {
    const request = new NextRequest(`http://test${url}`);
    const answer = await proxy(request);
    if (answer.status === 422) return shown(422, invalidMetadata, <InvalidSearch />);
    if (isRewrite(answer)) return shown(404, notFoundMetadata, <NotFound />);
    for (const [pattern, Page, metadata] of ROUTES) {
      const match = pattern.exec(request.nextUrl.pathname);
      if (!match) continue;
      const props = { params: Promise.resolve({ slug: match[1] }), searchParams: Promise.resolve(Object.fromEntries(request.nextUrl.searchParams)) };
      return shown(200, await metadata(props), await Page(props));
    }
    throw new Error(`no page at ${url}`);
  };
  return {
    get,
    async page(url: string) {
      const res = await get(url);
      expect(res.status, url).toBe(200);
      return res.html;
    },
  };
}

/** The slugs of the cards on a page, in the order they appear. */
const cards = (page: string) => [...page.matchAll(/<h2><a href="\/articles\/([^"]+)">/g)].map((m) => m[1]);
const notes = (numbers: number[]) => numbers.map((n) => `note-${n}`);
const range = (from: number, to: number) => Array.from({ length: from - to + 1 }, (_, i) => from - i);
const TAGS_28 = '<ul class="tags"><li><a href="/tags/architecture">Architecture</a></li><li><a href="/tags/bicycles">Bicycles</a></li><li><a href="/tags/cartography">Cartography</a></li></ul>';

test("ping answers", async () => {
  const res = ping();
  expect(res.status).toBe(200);
  expect(await res.text()).toBe('{"ok":true}');
});

test("the first page lists the 20 newest articles in order, each with its author, date, summary and link", async () => {
  const page = await setup().page("/");
  expect(cards(page)).toEqual(notes(range(30, 11)));
  expect(page).toContain('<h2><a href="/articles/note-29">Brisk notes, part 29</a></h2><p class="meta">Ben Brook · 2026-09-22</p><p>Summary of note 29.</p>');
  expect(page).toContain('<h2><a href="/articles/note-11">Amber notes, part 11</a></h2><p class="meta">Ben Brook · 2026-09-22</p>');
});

test("the second page lists the next ones; Newer and Older point to the right pages and the first page has no Newer", async () => {
  const t = setup();
  const second = await t.page("/?page=2");
  expect(cards(second)).toEqual(notes(range(10, 1)));
  expect(second).toContain('<a rel="prev" href="/?page=1">Newer</a> <span class="count">Page 2 of 2</span>');
  expect(second).not.toContain("Older");
  const first = await t.page("/");
  expect(first).toContain('<span class="count">Page 1 of 2</span> <a rel="next" href="/?page=2">Older</a>');
  expect(first).not.toContain("Newer");
});

test("a page past the last, page 0 and page=abc are each 404", async () => {
  const t = setup();
  for (const url of ["/?page=3", "/?page=0", "/?page=abc"]) expect((await t.get(url)).status, url).toBe(404);
});

test("a card shows the article's three tags as links in order of tag id", async () => {
  const page = await setup().page("/");
  expect(page).toContain(
    '<p>Summary of note 29.</p><ul class="tags"><li><a href="/tags/bicycles">Bicycles</a></li><li><a href="/tags/cartography">Cartography</a></li><li><a href="/tags/design">Design</a></li></ul>',
  );
  expect(page).toContain(`<p>Summary of note 28.</p>${TAGS_28}`);
});

test("the article page has the title, author, date, tags and bio", async () => {
  const page = await setup().page("/articles/note-28");
  expect(page).toContain(`<h1>Brisk notes, part 28</h1><p class="meta">Ada Archer · 2026-09-22</p>${TAGS_28}`);
  expect(page).toContain('<aside class="bio"><strong>Ada Archer</strong><p>Writes about maps &amp; bridges.</p></aside>');
});

test("the article page renders each paragraph of the body in its own p", async () => {
  const page = await setup().page("/articles/note-28");
  expect(page).toContain("</ul><p>First paragraph of note 28.</p><p>Second paragraph.</p><p>Third paragraph.</p></article>");
});

test("a title and a paragraph with <, & and a quote are escaped, on the article page and on a card", async () => {
  const t = setup();
  const article = await t.page("/articles/note-30");
  expect(article).toContain("<h1>Brisk R&amp;D &lt;notes&gt; &quot;part 30&quot;</h1>");
  expect(article).toContain("<p>Costs &amp; benefits: 3 &lt; 5 &gt; 2, as &quot;they&quot; say.</p>");
  const home = await t.page("/");
  expect(home).toContain('<h2><a href="/articles/note-30">Brisk R&amp;D &lt;notes&gt; &quot;part 30&quot;</a></h2>');
  expect(home + article).not.toContain("<notes>");
  // The <title> is written, and escaped, by Next.js from the page's metadata: the test sees the text it is given.
  expect((await t.get("/articles/note-30")).title).toBe('Brisk R&D <notes> "part 30" | Field Notes');
});

test("More by lists at most five other articles of the same author, newest first, and never the article itself", async () => {
  const t = setup();
  const more = (await t.page("/articles/note-28")).split("<h2>More by Ada Archer</h2>")[1];
  expect([...more.matchAll(/<li><a href="\/articles\/([^"]+)">/g)].map((m) => m[1])).toEqual(notes([25, 22, 19, 16, 13]));
  expect(more).toContain('<li><a href="/articles/note-25">Brisk notes, part 25</a></li>');
  const newest = (await t.page("/articles/note-30")).split("<h2>More by Cleo Castell</h2>")[1];
  expect(newest.match(/<li>/g)).toHaveLength(5);
  expect(newest).not.toContain("note-30");
});

test("an article that does not exist is 404, in the layout", async () => {
  const res = await setup().get("/articles/note-31");
  expect(res.status).toBe(404);
  expect(res.title).toBe("Not found | Field Notes");
  expect(res.html).toContain('<a class="site-name" href="/">Field Notes</a>');
  expect(res.html).toContain('<footer class="site-footer">');
});

test("the tag page lists only that tag's articles, newest first, with their count; its second page continues; an unknown tag is 404", async () => {
  const t = setup();
  const tagged = range(30, 1).filter((n) => [0, 1, 2].some((k) => (n + k) % 4 === 0));
  expect(tagged).toHaveLength(22);
  const first = await t.page("/tags/architecture");
  expect(first).toContain('<h1>Architecture</h1><p class="meta">22 articles</p>');
  expect(cards(first)).toEqual(notes(tagged.slice(0, 20)));
  expect(first).toContain('<span class="count">Page 1 of 2</span> <a rel="next" href="/tags/architecture?page=2">Older</a>');
  const second = await t.page("/tags/architecture?page=2");
  expect(cards(second)).toEqual(notes(tagged.slice(20)));
  expect(second).toContain('<a rel="prev" href="/tags/architecture?page=1">Newer</a>');
  expect((await t.get("/tags/zoology")).status).toBe(404);
  expect((await t.get("/tags/architecture?page=3")).status).toBe(404);
});

test("the search finds titles by prefix whatever the case of q, in order of title, at most 20", async () => {
  const t = setup();
  const page = await t.page("/search?q=AMBer%20n");
  expect(page).toContain("<h1>Search: amber n</h1>");
  // In order of title, which is the order of the text: part 1, part 10, part 11 ... and no more than 20 of the 24.
  expect(cards(page)).toEqual(notes([1, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 2, 20, 21, 22, 23, 24, 3, 4, 5]));
  expect(cards(await t.page("/search?q=bri"))).toHaveLength(6);
});

test("a search with no match says No articles.; a missing q, an empty one and one with % in it are each 422", async () => {
  const t = setup();
  expect(await t.page("/search?q=zonal")).toContain('<h1>Search: zonal</h1><p class="empty">No articles.</p>');
  for (const url of ["/search", "/search?q=", "/search?q=%20%20", "/search?q=amb%25"]) {
    const res = await t.get(url);
    expect(res.status, url).toBe(422);
    expect(res.title).toBe("Invalid | Field Notes");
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
    const res = await t.get(url);
    expect(res.title, url).toBe(title);
    expect(res.html).toContain('<link rel="stylesheet" href="/site.css"/>');
    expect(res.html).toContain('<a class="site-name" href="/">Field Notes</a>');
    for (const tag of ["Architecture", "Bicycles", "Cartography", "Design", "Economics"]) expect(res.html).toContain(`<a href="/tags/${tag.toLowerCase()}">${tag}</a>`);
    expect(res.html).toContain('<form action="/search" method="get"><input type="text" aria-label="Search articles" name="q"/> <button>Search</button></form>');
    expect(res.html).toContain('<footer class="site-footer"><div>Field Notes: a made-up site for measuring web frameworks.</div></footer>');
  }
});
