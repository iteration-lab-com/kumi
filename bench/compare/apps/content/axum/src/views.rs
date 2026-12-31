//! What the templates render: one struct per page, and the pieces they share.
use askama::Template;

pub const PER_PAGE: i64 = 20;

pub struct Tag {
    pub slug: String,
    pub name: String,
}

/// An article as it appears in a list.
pub struct Card {
    pub id: i64,
    pub slug: String,
    pub title: String,
    pub summary: String,
    pub published_ms: i64,
    pub author_name: String,
    pub tags: Vec<Tag>,
}

/// Where a page is in its list, and the address the links to its neighbours start with.
pub struct Paging {
    pub base: String,
    pub page: i64,
    pub pages: i64,
}

impl Paging {
    /// `page` as the query string gave it: digits only, from 1 to the last page. `None` is a page that does not exist.
    pub fn new(base: &str, page: Option<&str>, total: i64) -> Option<Paging> {
        let pages = ((total + PER_PAGE - 1) / PER_PAGE).max(1);
        let page = match page {
            None => 1,
            Some(text) if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) => text.parse().ok().filter(|n| (1..=pages).contains(n))?,
            Some(_) => return None,
        };
        Some(Paging { base: base.to_string(), page, pages })
    }

    pub fn offset(&self) -> i64 {
        (self.page - 1) * PER_PAGE
    }

    pub fn newer(&self) -> Option<i64> {
        (self.page > 1).then(|| self.page - 1)
    }

    pub fn older(&self) -> Option<i64> {
        (self.page < self.pages).then(|| self.page + 1)
    }
}

#[derive(Template)]
#[template(path = "home.html")]
pub struct HomePage {
    pub cards: Vec<Card>,
    pub paging: Paging,
}

pub struct Article {
    pub id: i64,
    pub title: String,
    pub body: String,
    pub published_ms: i64,
    pub author_id: i64,
    pub author_name: String,
    pub author_bio: String,
}

impl Article {
    /// Paragraphs are separated by an empty line.
    pub fn paragraphs(&self) -> impl Iterator<Item = &str> {
        self.body.split("\n\n")
    }
}

pub struct ArticleLink {
    pub slug: String,
    pub title: String,
}

#[derive(Template)]
#[template(path = "article.html")]
pub struct ArticlePage {
    pub article: Article,
    pub tags: Vec<Tag>,
    pub more: Vec<ArticleLink>,
}

#[derive(Template)]
#[template(path = "tag.html")]
pub struct TagPage {
    pub name: String,
    pub total: i64,
    pub cards: Vec<Card>,
    pub paging: Paging,
}

#[derive(Template)]
#[template(path = "search.html")]
pub struct SearchPage {
    pub q: String,
    pub cards: Vec<Card>,
}

#[derive(Template)]
#[template(path = "error.html")]
pub struct ErrorPage<'a> {
    pub title: &'a str,
    pub message: &'a str,
}

mod filters {
    use time::OffsetDateTime;

    /// Unix milliseconds as the UTC date, `2026-09-22`.
    #[askama::filter_fn]
    pub fn date(ms: &i64, _: &dyn askama::Values) -> askama::Result<String> {
        let at = OffsetDateTime::from_unix_timestamp(ms.div_euclid(1000)).map_err(|e| askama::Error::Custom(Box::new(e)))?;
        Ok(at.date().to_string())
    }
}
