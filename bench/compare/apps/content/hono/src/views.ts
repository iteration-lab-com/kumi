import { html } from "hono/html";
import type { Article, ArticleLink, Card, Paging, Tag } from "./site";

/** Unix milliseconds as the UTC date, `2026-09-22`. */
const date = (ms: number) => new Date(ms).toISOString().slice(0, 10);

const layout = (title: string, content: unknown) => html`<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>${title}</title>
<link rel="stylesheet" href="/static/site.css">
</head>
<body>
<header class="site-header"><div>
<a class="site-name" href="/">Field Notes</a>
<nav><a href="/tags/architecture">Architecture</a> <a href="/tags/bicycles">Bicycles</a> <a href="/tags/cartography">Cartography</a> <a href="/tags/design">Design</a> <a href="/tags/economics">Economics</a></nav>
<form action="/search" method="get"><input type="text" name="q" aria-label="Search articles"> <button>Search</button></form>
</div></header>
<main>
${content}
</main>
<footer class="site-footer"><div>Field Notes: a made-up site for measuring web frameworks.</div></footer>
</body>
</html>
`;

const tagList = (tags: Tag[]) => html`<ul class="tags">
${tags.map(
  (tag) => html`<li><a href="/tags/${tag.slug}">${tag.name}</a></li>
`,
)}</ul>`;

const card = (article: Card) => html`<article class="card">
<h2><a href="/articles/${article.slug}">${article.title}</a></h2>
<p class="meta">${article.author_name} · ${date(article.published_ms)}</p>
<p>${article.summary}</p>
${tagList(article.tags)}
</article>
`;

const pages = ({ base, page, pages }: Paging) => html`<nav class="pages">
${page > 1 ? html`<a href="${base}?page=${page - 1}" rel="prev">Newer</a>` : html`<span></span>`}
<span class="count">Page ${page} of ${pages}</span>
${page < pages ? html`<a href="${base}?page=${page + 1}" rel="next">Older</a>` : html`<span></span>`}
</nav>`;

export const homePage = (cards: Card[], where: Paging) =>
  layout(
    where.page > 1 ? `Field Notes, page ${where.page}` : "Field Notes",
    html`<h1>Latest articles</h1>
${cards.map(card)}${pages(where)}`,
  );

export const tagPage = (name: string, total: number, cards: Card[], where: Paging) =>
  layout(
    `${name} | Field Notes`,
    html`<h1>${name}</h1>
<p class="meta">${total === 1 ? "1 article" : `${total} articles`}</p>
${cards.map(card)}${pages(where)}`,
  );

export const searchPage = (q: string, cards: Card[]) =>
  layout(
    `Search: ${q} | Field Notes`,
    html`<h1>Search: ${q}</h1>
${cards.length > 0 ? cards.map(card) : html`<p class="empty">No articles.</p>`}`,
  );

export const articlePage = (article: Article, tags: Tag[], more: ArticleLink[]) =>
  layout(
    `${article.title} | Field Notes`,
    html`<article>
<h1>${article.title}</h1>
<p class="meta">${article.author_name} · ${date(article.published_ms)}</p>
${tagList(tags)}
${article.body.split("\n\n").map(
  (paragraph) => html`<p>${paragraph}</p>
`,
)}</article>
<aside class="bio">
<strong>${article.author_name}</strong>
<p>${article.author_bio}</p>
</aside>
<h2>More by ${article.author_name}</h2>
<ul class="more">
${more.map(
  (other) => html`<li><a href="/articles/${other.slug}">${other.title}</a></li>
`,
)}</ul>`,
  );

export const errorPage = (title: string, message: string) =>
  layout(
    `${title} | Field Notes`,
    html`<h1>${title}</h1>
<p class="empty">${message} <a href="/">Back to the first page</a></p>`,
  );
