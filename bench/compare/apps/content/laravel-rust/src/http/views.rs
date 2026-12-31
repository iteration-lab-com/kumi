//! What the views render: one struct per page, and the pieces they share.
use laravel::db;
use laravel::time::Timestamp;
use serde::Serialize;

pub const PER_PAGE: i64 = 20;

#[derive(Serialize, db::FromRow)]
pub struct Tag {
    pub slug: String,
    pub name: String,
}

/// An article as a list's query reads it.
#[derive(Serialize, db::FromRow)]
pub struct Listed {
    pub id: i64,
    pub slug: String,
    pub title: String,
    pub summary: String,
    pub published_ms: i64,
    pub author_name: String,
}

/// An article as it appears in a list: its row, and its tags in order of tag id.
#[derive(Serialize)]
pub struct Card {
    pub article: Listed,
    pub tags: Vec<Tag>,
}

/// Where a page is in its list, and the address the links to its neighbours start with.
#[derive(Serialize)]
pub struct Paging {
    pub base: String,
    pub page: i64,
    pub pages: i64,
    pub newer: Option<i64>,
    pub older: Option<i64>,
}

impl Paging {
    /// `page` as the query string gave it: digits only, from 1 to the last page. `None` is a page that does not exist.
    pub fn new(base: &str, page: Option<&str>, total: i64) -> Option<Paging> {
        let pages = ((total + PER_PAGE - 1) / PER_PAGE).max(1);
        let page: i64 = match page {
            None => 1,
            Some(text) if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) => text.parse().ok().filter(|n| (1..=pages).contains(n))?,
            Some(_) => return None,
        };

        Some(Paging {
            base: base.to_string(),
            page,
            pages,
            newer: (page > 1).then(|| page - 1),
            older: (page < pages).then(|| page + 1),
        })
    }

    pub fn offset(&self) -> i64 {
        (self.page - 1) * PER_PAGE
    }
}

#[derive(Serialize)]
pub struct HomePage {
    pub cards: Vec<Card>,
    pub paging: Paging,
}

#[derive(Serialize, db::FromRow)]
pub struct Article {
    pub id: i64,
    pub title: String,
    pub body: String,
    pub published_ms: i64,
    pub author_id: i64,
    pub author_name: String,
    pub author_bio: String,
}

#[derive(Serialize, db::FromRow)]
pub struct ArticleLink {
    pub slug: String,
    pub title: String,
}

#[derive(Serialize)]
pub struct ArticlePage {
    pub article: Article,
    pub tags: Vec<Tag>,
    pub more: Vec<ArticleLink>,
}

#[derive(Serialize)]
pub struct TagPage {
    pub name: String,
    pub total: i64,
    pub cards: Vec<Card>,
    pub paging: Paging,
}

#[derive(Serialize)]
pub struct SearchPage {
    pub q: String,
    pub cards: Vec<Card>,
}

/// Unix milliseconds as the UTC date, `2026-09-22`, for `{{ published_ms|day }}`.
pub fn day(ms: i64) -> String {
    Timestamp::from_millisecond(ms).map(|at| at.strftime("%Y-%m-%d").to_string()).unwrap_or_default()
}
