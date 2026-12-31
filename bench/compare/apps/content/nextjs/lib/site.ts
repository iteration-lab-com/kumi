import { cache } from "react";
import { open, type Db } from "./db";

export const PER_PAGE = 20;

export type Tag = { slug: string; name: string };
export type Card = { id: number; slug: string; title: string; summary: string; published_ms: number; author_name: string; tags: Tag[] };
export type Article = { id: number; title: string; body: string; published_ms: number; author_id: number; author_name: string; author_bio: string };
export type Where = { base: string; page: number; pages: number };

const CARD_COLUMNS = "articles.id, articles.slug, articles.title, articles.summary, articles.published_ms, authors.name AS author_name";

/** The site's queries on one database: statements prepared once, reused for every request. */
function siteOn(db: Db) {
  const countArticles = db.prepare<[], number>("SELECT COUNT(*) FROM articles").pluck();
  const listArticles = db.prepare<[number, number], Card>(
    `SELECT ${CARD_COLUMNS} FROM articles JOIN authors ON authors.id = articles.author_id
     ORDER BY articles.id DESC LIMIT ? OFFSET ?`,
  );
  const findArticle = db.prepare<[string], Article>(
    `SELECT articles.id, articles.title, articles.body, articles.published_ms,
            authors.id AS author_id, authors.name AS author_name, authors.bio AS author_bio
     FROM articles JOIN authors ON authors.id = articles.author_id WHERE articles.slug = ?`,
  );
  const articleExists = db.prepare<[string], number>("SELECT 1 FROM articles WHERE slug = ?").pluck();
  const tagsOfArticle = db.prepare<[number], Tag>(
    `SELECT tags.slug, tags.name FROM article_tags JOIN tags ON tags.id = article_tags.tag_id
     WHERE article_tags.article_id = ? ORDER BY article_tags.tag_id`,
  );
  const moreByAuthor = db.prepare<[number, number], { slug: string; title: string }>(
    "SELECT slug, title FROM articles WHERE author_id = ? AND id != ? ORDER BY id DESC LIMIT 5",
  );
  const findTag = db.prepare<[string], { id: number; name: string; total: number }>(
    `SELECT id, name, (SELECT COUNT(*) FROM article_tags WHERE article_tags.tag_id = tags.id) AS total
     FROM tags WHERE slug = ?`,
  );
  const listTagged = db.prepare<[number, number, number], Card>(
    `SELECT ${CARD_COLUMNS} FROM article_tags
     JOIN articles ON articles.id = article_tags.article_id JOIN authors ON authors.id = articles.author_id
     WHERE article_tags.tag_id = ? ORDER BY article_tags.article_id DESC LIMIT ? OFFSET ?`,
  );
  const searchTitles = db.prepare<[string, string, number], Card>(
    `SELECT ${CARD_COLUMNS} FROM articles JOIN authors ON authors.id = articles.author_id
     WHERE articles.title_key >= ? AND articles.title_key < ? ORDER BY articles.title_key, articles.id LIMIT ?`,
  );
  // The tags of every card of a list in one query. One prepared statement per number of cards, made when first needed.
  const tagsOfMany = new Map<number, ReturnType<typeof db.prepare<number[], Tag & { article_id: number }>>>();

  /** The rows of a list as cards, each with its tags in order of tag id. */
  function withTags(rows: Card[]) {
    if (rows.length === 0) return rows;
    let statement = tagsOfMany.get(rows.length);
    if (!statement) {
      statement = db.prepare(
        `SELECT article_tags.article_id, tags.slug, tags.name
         FROM article_tags JOIN tags ON tags.id = article_tags.tag_id
         WHERE article_tags.article_id IN (${rows.map(() => "?").join(", ")})
         ORDER BY article_tags.article_id, article_tags.tag_id`,
      );
      tagsOfMany.set(rows.length, statement);
    }
    const byArticle = new Map(rows.map((row) => [row.id, (row.tags = [] as Tag[])]));
    for (const { article_id, slug, name } of statement.all(...rows.map((row) => row.id))) byArticle.get(article_id)!.push({ slug, name });
    return rows;
  }

  return {
    countArticles: () => countArticles.get()!,
    listArticles: (page: number) => withTags(listArticles.all(PER_PAGE, (page - 1) * PER_PAGE)),
    findArticle: (slug: string) => findArticle.get(slug),
    articleExists: (slug: string) => articleExists.get(slug) !== undefined,
    tagsOfArticle: (id: number) => tagsOfArticle.all(id),
    moreByAuthor: (author: number, except: number) => moreByAuthor.all(author, except),
    findTag: (slug: string) => findTag.get(slug),
    listTagged: (tag: number, page: number) => withTags(listTagged.all(tag, PER_PAGE, (page - 1) * PER_PAGE)),
    /** Titles that start with q are those from q up to, not including, q with its last character raised by one. */
    search: (q: string) => withTags(searchTitles.all(q, q.slice(0, -1) + String.fromCharCode(q.charCodeAt(q.length - 1) + 1), PER_PAGE)),
  };
}

let current: ReturnType<typeof siteOn> | undefined;

/** The queries on the site's database (`DB`), opened at the first request that needs it. */
export function site() {
  return (current ??= siteOn(open(process.env.DB ?? "content.db")));
}

/** Point the site at another database: the tests give every test its own. */
export function setDatabase(db: Db) {
  current = siteOn(db);
}

// What a page and its generateMetadata both read is read once per request: React's cache() lasts for one render.
export const articleBySlug = cache((slug: string) => site().findArticle(slug));
export const tagBySlug = cache((slug: string) => site().findTag(slug));

/** `page` as the query string gave it: digits only, from 1 to the last page. null is a page that does not exist. */
export function paging(base: string, page: string | string[] | undefined, total: number): Where | null {
  const pages = Math.max(1, Math.ceil(total / PER_PAGE));
  if (page === undefined) return { base, page: 1, pages };
  if (typeof page !== "string" || !/^[0-9]+$/.test(page)) return null;
  const n = Number(page);
  return n >= 1 && n <= pages ? { base, page: n, pages } : null;
}

/** Unix milliseconds as the UTC date, `2026-09-22`. */
export const date = (ms: number) => new Date(ms).toISOString().slice(0, 10);
