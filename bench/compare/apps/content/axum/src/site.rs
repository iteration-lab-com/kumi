//! The four pages: their queries and their handlers.
use crate::db::Db;
use crate::error::AppError;
use crate::views::{Article, ArticleLink, ArticlePage, Card, HomePage, PER_PAGE, Paging, SearchPage, Tag, TagPage};
use askama::Template;
use axum::extract::{Path, Query, State};
use axum::response::Html;
use rusqlite::{Connection, OptionalExtension, Row, params_from_iter};
use serde::Deserialize;
use std::collections::HashMap;

const MAX_QUERY_LENGTH: usize = 40; // bench-edit

const CARD_COLUMNS: &str = "articles.id, articles.slug, articles.title, articles.summary, articles.published_ms, authors.name";

fn card(r: &Row) -> rusqlite::Result<Card> {
    Ok(Card { id: r.get(0)?, slug: r.get(1)?, title: r.get(2)?, summary: r.get(3)?, published_ms: r.get(4)?, author_name: r.get(5)?, tags: Vec::new() })
}

/// The tags of every card of a list in one query, each card's in order of tag id.
fn add_tags(conn: &Connection, cards: &mut [Card]) -> rusqlite::Result<()> {
    if cards.is_empty() {
        return Ok(());
    }
    let marks = vec!["?"; cards.len()].join(", ");
    let sql = format!(
        "SELECT article_tags.article_id, tags.slug, tags.name \
         FROM article_tags JOIN tags ON tags.id = article_tags.tag_id \
         WHERE article_tags.article_id IN ({marks}) ORDER BY article_tags.article_id, article_tags.tag_id"
    );
    let mut by_article: HashMap<i64, Vec<Tag>> = HashMap::with_capacity(cards.len());
    let mut statement = conn.prepare_cached(&sql)?;
    let mut rows = statement.query(params_from_iter(cards.iter().map(|c| c.id)))?;
    while let Some(r) = rows.next()? {
        by_article.entry(r.get(0)?).or_default().push(Tag { slug: r.get(1)?, name: r.get(2)? });
    }
    for card in cards {
        card.tags = by_article.remove(&card.id).unwrap_or_default();
    }
    Ok(())
}

#[derive(Deserialize)]
pub struct PageParams {
    page: Option<String>,
}

pub async fn home(State(db): State<Db>, Query(params): Query<PageParams>) -> Result<Html<String>, AppError> {
    let page = db
        .read(move |conn| {
            let total: i64 = conn.prepare_cached("SELECT COUNT(*) FROM articles")?.query_row([], |r| r.get(0))?;
            let Some(paging) = Paging::new("/", params.page.as_deref(), total) else { return Ok(None) };
            let mut cards = conn
                .prepare_cached(&format!(
                    "SELECT {CARD_COLUMNS} FROM articles JOIN authors ON authors.id = articles.author_id \
                     ORDER BY articles.id DESC LIMIT ?1 OFFSET ?2"
                ))?
                .query_map((PER_PAGE, paging.offset()), card)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            add_tags(conn, &mut cards)?;
            Ok(Some(HomePage { cards, paging }))
        })
        .await?
        .ok_or(AppError::NotFound)?;
    Ok(Html(page.render()?))
}

pub async fn article(State(db): State<Db>, Path(slug): Path<String>) -> Result<Html<String>, AppError> {
    let page = db
        .read(move |conn| {
            let article = conn
                .prepare_cached(
                    "SELECT articles.id, articles.title, articles.body, articles.published_ms, authors.id, authors.name, authors.bio \
                     FROM articles JOIN authors ON authors.id = articles.author_id WHERE articles.slug = ?1",
                )?
                .query_row([&slug], |r| {
                    Ok(Article {
                        id: r.get(0)?,
                        title: r.get(1)?,
                        body: r.get(2)?,
                        published_ms: r.get(3)?,
                        author_id: r.get(4)?,
                        author_name: r.get(5)?,
                        author_bio: r.get(6)?,
                    })
                })
                .optional()?;
            let Some(article) = article else { return Ok(None) };
            let tags = conn
                .prepare_cached(
                    "SELECT tags.slug, tags.name FROM article_tags JOIN tags ON tags.id = article_tags.tag_id \
                     WHERE article_tags.article_id = ?1 ORDER BY article_tags.tag_id",
                )?
                .query_map([article.id], |r| Ok(Tag { slug: r.get(0)?, name: r.get(1)? }))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let more = conn
                .prepare_cached("SELECT slug, title FROM articles WHERE author_id = ?1 AND id != ?2 ORDER BY id DESC LIMIT 5")?
                .query_map((article.author_id, article.id), |r| Ok(ArticleLink { slug: r.get(0)?, title: r.get(1)? }))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(Some(ArticlePage { article, tags, more }))
        })
        .await?
        .ok_or(AppError::NotFound)?;
    Ok(Html(page.render()?))
}

pub async fn tag(State(db): State<Db>, Path(slug): Path<String>, Query(params): Query<PageParams>) -> Result<Html<String>, AppError> {
    let page = db
        .read(move |conn| {
            let found = conn
                .prepare_cached("SELECT id, name, (SELECT COUNT(*) FROM article_tags WHERE article_tags.tag_id = tags.id) FROM tags WHERE slug = ?1")?
                .query_row([&slug], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?)))
                .optional()?;
            let Some((id, name, total)) = found else { return Ok(None) };
            let Some(paging) = Paging::new(&format!("/tags/{slug}"), params.page.as_deref(), total) else { return Ok(None) };
            let mut cards = conn
                .prepare_cached(&format!(
                    "SELECT {CARD_COLUMNS} FROM article_tags \
                     JOIN articles ON articles.id = article_tags.article_id JOIN authors ON authors.id = articles.author_id \
                     WHERE article_tags.tag_id = ?1 ORDER BY article_tags.article_id DESC LIMIT ?2 OFFSET ?3"
                ))?
                .query_map((id, PER_PAGE, paging.offset()), card)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            add_tags(conn, &mut cards)?;
            Ok(Some(TagPage { name, total, cards, paging }))
        })
        .await?
        .ok_or(AppError::NotFound)?;
    Ok(Html(page.render()?))
}

#[derive(Deserialize)]
pub struct SearchParams {
    q: Option<String>,
}

pub async fn search(State(db): State<Db>, Query(params): Query<SearchParams>) -> Result<Html<String>, AppError> {
    let q = params.q.as_deref().unwrap_or("").trim_matches(' ').to_ascii_lowercase();
    if q.is_empty() || q.len() > MAX_QUERY_LENGTH || !q.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b' ') {
        return Err(AppError::Invalid("Search for 1 to 40 letters, digits and spaces."));
    }
    // Titles that start with q are those from q up to, not including, q with its last character raised by one.
    let mut upper = q.clone().into_bytes();
    *upper.last_mut().expect("q is not empty") += 1;
    let upper = String::from_utf8(upper).expect("ASCII");
    let page = db
        .read(move |conn| {
            let mut cards = conn
                .prepare_cached(&format!(
                    "SELECT {CARD_COLUMNS} FROM articles JOIN authors ON authors.id = articles.author_id \
                     WHERE articles.title_key >= ?1 AND articles.title_key < ?2 ORDER BY articles.title_key, articles.id LIMIT ?3"
                ))?
                .query_map((&q, &upper, PER_PAGE), card)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            add_tags(conn, &mut cards)?;
            Ok(SearchPage { q, cards })
        })
        .await?;
    Ok(Html(page.render()?))
}

pub async fn not_found() -> AppError {
    AppError::NotFound
}
