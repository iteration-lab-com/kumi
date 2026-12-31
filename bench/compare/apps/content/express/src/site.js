const express = require("express");

const PER_PAGE = 20;
const MAX_QUERY_LENGTH = 40; // bench-edit

const CARD_COLUMNS = "articles.id, articles.slug, articles.title, articles.summary, articles.published_ms, authors.name AS author_name";

/** `page` as the query string gave it: digits only, from 1 to the last page. `null` is a page that does not exist. */
function paging(base, page, total) {
  const pages = Math.max(1, Math.ceil(total / PER_PAGE));
  if (page === undefined) return { base, page: 1, pages };
  if (typeof page !== "string" || !/^[0-9]+$/.test(page)) return null;
  const n = Number(page);
  return n >= 1 && n <= pages ? { base, page: n, pages } : null;
}

module.exports = function site(db) {
  const router = express.Router();

  const countArticles = db.prepare("SELECT COUNT(*) FROM articles").pluck();
  const listArticles = db.prepare(
    `SELECT ${CARD_COLUMNS} FROM articles JOIN authors ON authors.id = articles.author_id
     ORDER BY articles.id DESC LIMIT ? OFFSET ?`,
  );
  const findArticle = db.prepare(
    `SELECT articles.id, articles.title, articles.body, articles.published_ms,
            authors.id AS author_id, authors.name AS author_name, authors.bio AS author_bio
     FROM articles JOIN authors ON authors.id = articles.author_id WHERE articles.slug = ?`,
  );
  const tagsOfArticle = db.prepare(
    `SELECT tags.slug, tags.name FROM article_tags JOIN tags ON tags.id = article_tags.tag_id
     WHERE article_tags.article_id = ? ORDER BY article_tags.tag_id`,
  );
  const moreByAuthor = db.prepare("SELECT slug, title FROM articles WHERE author_id = ? AND id != ? ORDER BY id DESC LIMIT 5");
  const findTag = db.prepare(
    `SELECT id, name, (SELECT COUNT(*) FROM article_tags WHERE article_tags.tag_id = tags.id) AS total
     FROM tags WHERE slug = ?`,
  );
  const listTagged = db.prepare(
    `SELECT ${CARD_COLUMNS} FROM article_tags
     JOIN articles ON articles.id = article_tags.article_id JOIN authors ON authors.id = articles.author_id
     WHERE article_tags.tag_id = ? ORDER BY article_tags.article_id DESC LIMIT ? OFFSET ?`,
  );
  const searchTitles = db.prepare(
    `SELECT ${CARD_COLUMNS} FROM articles JOIN authors ON authors.id = articles.author_id
     WHERE articles.title_key >= ? AND articles.title_key < ? ORDER BY articles.title_key, articles.id LIMIT ?`,
  );
  // The tags of every card of a list in one query. One prepared statement per number of cards, made when first needed.
  const tagsOfMany = new Map();

  /** The rows of a list as cards, each with its tags in order of tag id. */
  function withTags(rows) {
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
    const byArticle = new Map(rows.map((row) => [row.id, (row.tags = [])]));
    for (const tag of statement.all(rows.map((row) => row.id))) byArticle.get(tag.article_id).push(tag);
    return rows;
  }

  const notFound = (res) => res.status(404).render("error", { title: "Not found", message: "This page does not exist." });

  router.get("/", (req, res) => {
    const where = paging("/", req.query.page, countArticles.get());
    if (!where) return notFound(res);
    res.render("home", { cards: withTags(listArticles.all(PER_PAGE, (where.page - 1) * PER_PAGE)), where });
  });

  router.get("/articles/:slug", (req, res) => {
    const article = findArticle.get(req.params.slug);
    if (!article) return notFound(res);
    res.render("article", {
      article,
      paragraphs: article.body.split("\n\n"),
      tags: tagsOfArticle.all(article.id),
      more: moreByAuthor.all(article.author_id, article.id),
    });
  });

  router.get("/tags/:slug", (req, res) => {
    const tag = findTag.get(req.params.slug);
    const where = tag && paging(`/tags/${req.params.slug}`, req.query.page, tag.total);
    if (!where) return notFound(res);
    res.render("tag", { tag, cards: withTags(listTagged.all(tag.id, PER_PAGE, (where.page - 1) * PER_PAGE)), where });
  });

  router.get("/search", (req, res) => {
    const q = (typeof req.query.q === "string" ? req.query.q : "").replace(/^ +| +$/g, "").toLowerCase();
    if (q.length < 1 || q.length > MAX_QUERY_LENGTH || !/^[a-z0-9 ]+$/.test(q)) {
      return res.status(422).render("error", { title: "Invalid", message: "Search for 1 to 40 letters, digits and spaces." });
    }
    // Titles that start with q are those from q up to, not including, q with its last character raised by one.
    const upper = q.slice(0, -1) + String.fromCharCode(q.charCodeAt(q.length - 1) + 1);
    res.render("search", { q, cards: withTags(searchTitles.all(q, upper, PER_PAGE)) });
  });

  return router;
};
