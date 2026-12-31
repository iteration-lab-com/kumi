import type { Database } from "bun:sqlite";
import { Hono } from "hono";
import { articlePage, errorPage, homePage, searchPage, tagPage } from "./views";

const PER_PAGE = 20;
const MAX_QUERY_LENGTH = 40; // bench-edit

export type Tag = { slug: string; name: string };
export type Card = { id: number; slug: string; title: string; summary: string; published_ms: number; author_name: string; tags: Tag[] };
export type Article = { id: number; title: string; body: string; published_ms: number; author_id: number; author_name: string; author_bio: string };
export type ArticleLink = { slug: string; title: string };
export type Paging = { base: string; page: number; pages: number };
type CardRow = Omit<Card, "tags">;
type TagRow = Tag & { article_id: number };

const CARD_COLUMNS = "articles.id, articles.slug, articles.title, articles.summary, articles.published_ms, authors.name AS author_name";

/** `page` as the query string gave it: digits only, from 1 to the last page. `null` is a page that does not exist. */
function paging(base: string, page: string | undefined, total: number): Paging | null {
  const pages = Math.max(1, Math.ceil(total / PER_PAGE));
  if (page === undefined) return { base, page: 1, pages };
  if (!/^[0-9]+$/.test(page)) return null;
  const n = Number(page);
  return n >= 1 && n <= pages ? { base, page: n, pages } : null;
}

export function site(db: Database) {
  const app = new Hono();

  const countArticles = db.query<{ total: number }, []>("SELECT COUNT(*) AS total FROM articles");
  const listArticles = db.query<CardRow, [number, number]>(
    `SELECT ${CARD_COLUMNS} FROM articles JOIN authors ON authors.id = articles.author_id
     ORDER BY articles.id DESC LIMIT ?1 OFFSET ?2`,
  );
  const findArticle = db.query<Article, [string]>(
    `SELECT articles.id, articles.title, articles.body, articles.published_ms,
            authors.id AS author_id, authors.name AS author_name, authors.bio AS author_bio
     FROM articles JOIN authors ON authors.id = articles.author_id WHERE articles.slug = ?1`,
  );
  const tagsOfArticle = db.query<Tag, [number]>(
    `SELECT tags.slug, tags.name FROM article_tags JOIN tags ON tags.id = article_tags.tag_id
     WHERE article_tags.article_id = ?1 ORDER BY article_tags.tag_id`,
  );
  const moreByAuthor = db.query<ArticleLink, [number, number]>(
    "SELECT slug, title FROM articles WHERE author_id = ?1 AND id != ?2 ORDER BY id DESC LIMIT 5",
  );
  const findTag = db.query<{ id: number; name: string; total: number }, [string]>(
    `SELECT id, name, (SELECT COUNT(*) FROM article_tags WHERE article_tags.tag_id = tags.id) AS total
     FROM tags WHERE slug = ?1`,
  );
  const listTagged = db.query<CardRow, [number, number, number]>(
    `SELECT ${CARD_COLUMNS} FROM article_tags
     JOIN articles ON articles.id = article_tags.article_id JOIN authors ON authors.id = articles.author_id
     WHERE article_tags.tag_id = ?1 ORDER BY article_tags.article_id DESC LIMIT ?2 OFFSET ?3`,
  );
  const searchTitles = db.query<CardRow, [string, string, number]>(
    `SELECT ${CARD_COLUMNS} FROM articles JOIN authors ON authors.id = articles.author_id
     WHERE articles.title_key >= ?1 AND articles.title_key < ?2 ORDER BY articles.title_key, articles.id LIMIT ?3`,
  );

  /** The rows of a list as cards, with the tags of all of them from one query, each card's in order of tag id. */
  function withTags(rows: CardRow[]): Card[] {
    if (rows.length === 0) return [];
    // db.query keeps the prepared statement for each text, so this is prepared once per number of cards.
    const tagRows = db
      .query<TagRow, number[]>(
        `SELECT article_tags.article_id, tags.slug, tags.name
         FROM article_tags JOIN tags ON tags.id = article_tags.tag_id
         WHERE article_tags.article_id IN (${rows.map(() => "?").join(", ")})
         ORDER BY article_tags.article_id, article_tags.tag_id`,
      )
      .all(...rows.map((row) => row.id));
    const byArticle = new Map<number, Tag[]>();
    for (const tag of tagRows) {
      const tags = byArticle.get(tag.article_id);
      if (tags) tags.push(tag);
      else byArticle.set(tag.article_id, [tag]);
    }
    return rows.map((row) => ({ ...row, tags: byArticle.get(row.id) ?? [] }));
  }

  const notFound = () => errorPage("Not found", "This page does not exist.");

  app.get("/", (c) => {
    const where = paging("/", c.req.query("page"), countArticles.get()!.total);
    if (!where) return c.html(notFound(), 404);
    return c.html(homePage(withTags(listArticles.all(PER_PAGE, (where.page - 1) * PER_PAGE)), where));
  });

  app.get("/articles/:slug", (c) => {
    const article = findArticle.get(c.req.param("slug"));
    if (!article) return c.html(notFound(), 404);
    return c.html(articlePage(article, tagsOfArticle.all(article.id), moreByAuthor.all(article.author_id, article.id)));
  });

  app.get("/tags/:slug", (c) => {
    const slug = c.req.param("slug");
    const tag = findTag.get(slug);
    const where = tag && paging(`/tags/${slug}`, c.req.query("page"), tag.total);
    if (!tag || !where) return c.html(notFound(), 404);
    return c.html(tagPage(tag.name, tag.total, withTags(listTagged.all(tag.id, PER_PAGE, (where.page - 1) * PER_PAGE)), where));
  });

  app.get("/search", (c) => {
    const q = (c.req.query("q") ?? "").replace(/^ +| +$/g, "").toLowerCase();
    if (q.length < 1 || q.length > MAX_QUERY_LENGTH || !/^[a-z0-9 ]+$/.test(q)) {
      return c.html(errorPage("Invalid", "Search for 1 to 40 letters, digits and spaces."), 422);
    }
    // Titles that start with q are those from q up to, not including, q with its last character raised by one.
    const upper = q.slice(0, -1) + String.fromCharCode(q.charCodeAt(q.length - 1) + 1);
    return c.html(searchPage(q, withTags(searchTitles.all(q, upper, PER_PAGE))));
  });

  return app;
}
