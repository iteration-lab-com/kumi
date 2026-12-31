//! The four pages: their queries and their handlers.
use std::collections::HashMap;

use laravel::db;
use laravel::prelude::*;
use laravel::view::View;

use crate::http::views::{Article, ArticleLink, ArticlePage, Card, HomePage, Listed, PER_PAGE, Paging, SearchPage, Tag, TagPage};

const MAX_QUERY_LENGTH: usize = 40; // bench-edit

#[derive(db::FromRow)]
struct CardTag {
    article_id: i64,
    slug: String,
    name: String,
}

/// The articles of a list as cards: the tags of all of them in one query, each card's in order of tag id.
async fn cards(articles: Vec<Listed>) -> laravel::Result<Vec<Card>> {
    if articles.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<i64> = articles.iter().map(|article| article.id).collect();
    let rows = db::query!(
        "SELECT article_tags.article_id, tags.slug, tags.name \
         FROM article_tags JOIN tags ON tags.id = article_tags.tag_id \
         WHERE article_tags.article_id IN ({...ids}) ORDER BY article_tags.article_id, article_tags.tag_id"
    )
    .select_as::<CardTag>()
    .await?;
    let mut by_article: HashMap<i64, Vec<Tag>> = HashMap::with_capacity(articles.len());
    for row in rows {
        by_article.entry(row.article_id).or_default().push(Tag { slug: row.slug, name: row.name });
    }

    Ok(articles
        .into_iter()
        .map(|article| Card { tags: by_article.remove(&article.id).unwrap_or_default(), article })
        .collect())
}

/// `?page=`, as text: a page that is not a number is a page that does not exist, not a filter to drop.
#[laravel::query]
pub struct PageQuery {
    page: Option<String>,
}

pub async fn home(Query(query): Query<PageQuery>) -> laravel::Result<View> {
    let total = db::query!("SELECT COUNT(*) FROM articles").scalar::<i64>().await?.unwrap_or(0);
    let paging = Paging::new("/", query.page.as_deref(), total).or_abort(404)?;
    let offset = paging.offset();
    let articles = db::query!(
        "SELECT articles.id, articles.slug, articles.title, articles.summary, articles.published_ms, authors.name AS author_name \
         FROM articles JOIN authors ON authors.id = articles.author_id \
         ORDER BY articles.id DESC LIMIT {PER_PAGE} OFFSET {offset}"
    )
    .select_as::<Listed>()
    .await?;
    let cards = cards(articles).await?;

    Ok(view("home", HomePage { cards, paging }))
}

pub async fn article(Params(slug): Params<String>) -> laravel::Result<View> {
    let article: Article = db::query!(
        "SELECT articles.id, articles.title, articles.body, articles.published_ms, \
         authors.id AS author_id, authors.name AS author_name, authors.bio AS author_bio \
         FROM articles JOIN authors ON authors.id = articles.author_id WHERE articles.slug = {slug}"
    )
    .select_one_as()
    .await?
    .or_abort(404)?;
    let tags = db::query!(
        "SELECT tags.slug, tags.name FROM article_tags JOIN tags ON tags.id = article_tags.tag_id \
         WHERE article_tags.article_id = {article.id} ORDER BY article_tags.tag_id"
    )
    .select_as::<Tag>()
    .await?;
    let more = db::query!(
        "SELECT slug, title FROM articles WHERE author_id = {article.author_id} AND id != {article.id} ORDER BY id DESC LIMIT 5"
    )
    .select_as::<ArticleLink>()
    .await?;

    Ok(view("article", ArticlePage { article, tags, more }))
}

#[derive(db::FromRow)]
struct FoundTag {
    id: i64,
    name: String,
    total: i64,
}

pub async fn tag(Params(slug): Params<String>, Query(query): Query<PageQuery>) -> laravel::Result<View> {
    let found: FoundTag = db::query!(
        "SELECT id, name, (SELECT COUNT(*) FROM article_tags WHERE article_tags.tag_id = tags.id) AS total FROM tags WHERE slug = {slug}"
    )
    .select_one_as()
    .await?
    .or_abort(404)?;
    let paging = Paging::new(&format!("/tags/{slug}"), query.page.as_deref(), found.total).or_abort(404)?;
    let offset = paging.offset();
    let articles = db::query!(
        "SELECT articles.id, articles.slug, articles.title, articles.summary, articles.published_ms, authors.name AS author_name \
         FROM article_tags \
         JOIN articles ON articles.id = article_tags.article_id JOIN authors ON authors.id = articles.author_id \
         WHERE article_tags.tag_id = {found.id} ORDER BY article_tags.article_id DESC LIMIT {PER_PAGE} OFFSET {offset}"
    )
    .select_as::<Listed>()
    .await?;
    let cards = cards(articles).await?;

    Ok(view("tag", TagPage { name: found.name, total: found.total, cards, paging }))
}

#[laravel::query]
pub struct SearchQuery {
    q: Option<String>,
}

pub async fn search(Query(query): Query<SearchQuery>) -> laravel::Result<View> {
    let q = query.q.as_deref().unwrap_or("").trim_matches(' ').to_ascii_lowercase();
    if q.is_empty() || q.len() > MAX_QUERY_LENGTH || !q.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b' ') {
        laravel::abort!(422, "Search for 1 to 40 letters, digits and spaces.");
    }
    // Titles that start with q are those from q up to, not including, q with its last character raised by one.
    let mut upper = q.clone().into_bytes();
    if let Some(last) = upper.last_mut() {
        *last += 1;
    }
    let upper = String::from_utf8_lossy(&upper).into_owned();
    let articles = db::query!(
        "SELECT articles.id, articles.slug, articles.title, articles.summary, articles.published_ms, authors.name AS author_name \
         FROM articles JOIN authors ON authors.id = articles.author_id \
         WHERE articles.title_key >= {q} AND articles.title_key < {upper} ORDER BY articles.title_key, articles.id LIMIT {PER_PAGE}"
    )
    .select_as::<Listed>()
    .await?;
    let cards = cards(articles).await?;

    Ok(view("search", SearchPage { q, cards }))
}
