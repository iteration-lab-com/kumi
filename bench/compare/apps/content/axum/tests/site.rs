//! The fourteen tests of bench/compare/apps/content/SPEC.md, each on a fresh database with its own rows.
use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use content_axum::{app, db::Db};
use http_body_util::BodyExt;
use rusqlite::Connection;
use tempfile::TempDir;
use tower::ServiceExt;

const SCHEMA: &str = include_str!("../../schema.sql");

/// 3 authors, 4 tags, 30 articles with three tags each. Articles 1 to 24 are "Amber notes, part N",
/// 25 to 29 "Brisk notes, part N", and article 30 has a title and a first paragraph that must be
/// escaped. Author of article N: (N - 1) % 3 + 1. Tags of article N: (N + k) % 4 + 1 for k = 0, 1, 2.
const SITE: &str = r#"
INSERT INTO authors (id, name, bio) VALUES (1, 'Ada Archer', 'Writes about maps & bridges.'), (2, 'Ben Brook', 'Rides to work.'), (3, 'Cleo Castell', 'Draws plans.');
INSERT INTO tags (id, slug, name) VALUES (1, 'architecture', 'Architecture'), (2, 'bicycles', 'Bicycles'), (3, 'cartography', 'Cartography'), (4, 'design', 'Design');
INSERT INTO articles (id, slug, author_id, title, title_key, summary, body, published_ms)
  WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 29)
  SELECT i, 'note-' || i, (i - 1) % 3 + 1,
         CASE WHEN i <= 24 THEN 'Amber' ELSE 'Brisk' END || ' notes, part ' || i,
         CASE WHEN i <= 24 THEN 'amber' ELSE 'brisk' END || ' notes, part ' || i,
         'Summary of note ' || i || '.',
         'First paragraph of note ' || i || '.' || char(10) || char(10) || 'Second paragraph.' || char(10) || char(10) || 'Third paragraph.',
         1790000000000 + i * 3600000
  FROM n;
INSERT INTO articles (id, slug, author_id, title, title_key, summary, body, published_ms) VALUES
  (30, 'note-30', 3, 'Brisk R&D <notes> "part 30"', 'brisk r&d <notes> "part 30"', 'Summary of note 30.',
   'Costs & benefits: 3 < 5 > 2, as "they" say.' || char(10) || char(10) || 'Second paragraph.', 1790108000000);
INSERT INTO article_tags (tag_id, article_id)
  WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 30), k(k) AS (VALUES (0), (1), (2))
  SELECT (i + k) % 4 + 1, i FROM n, k;
"#;

struct TestApp {
    app: Router,
    _dir: TempDir,
}

impl TestApp {
    fn new() -> TestApp {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("test.db");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        conn.execute_batch(SITE).unwrap();
        TestApp { app: app(Db::open(path.to_str().unwrap()).unwrap()), _dir: dir }
    }

    async fn get(&self, path: &str) -> (StatusCode, String) {
        let request = Request::get(path).header(header::ACCEPT, "text/html").body(Body::empty()).unwrap();
        let response = self.app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        (status, String::from_utf8(body.to_vec()).unwrap())
    }

    async fn page(&self, path: &str) -> String {
        let (status, body) = self.get(path).await;
        assert_eq!(status, StatusCode::OK, "{path}");
        body
    }
}

/// The slugs of the cards on a page, in the order they appear.
fn cards(page: &str) -> Vec<&str> {
    page.split("<h2><a href=\"/articles/").skip(1).map(|rest| rest.split('"').next().unwrap()).collect()
}

fn notes(numbers: impl IntoIterator<Item = i64>) -> Vec<String> {
    numbers.into_iter().map(|n| format!("note-{n}")).collect()
}

#[tokio::test]
async fn ping_answers() {
    let t = TestApp::new();
    let response = t.app.clone().oneshot(Request::get("/ping").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(&response.into_body().collect().await.unwrap().to_bytes()[..], br#"{"ok":true}"#);
}

#[tokio::test]
async fn the_first_page_lists_the_20_newest_articles_in_order() {
    let page = TestApp::new().page("/").await;
    assert_eq!(cards(&page), notes((11..=30).rev()));
    assert!(
        page.contains(
            "<h2><a href=\"/articles/note-29\">Brisk notes, part 29</a></h2>\n<p class=\"meta\">Ben Brook · 2026-09-22</p>\n<p>Summary of note 29.</p>"
        )
    );
    assert!(page.contains("<h2><a href=\"/articles/note-11\">Amber notes, part 11</a></h2>\n<p class=\"meta\">Ben Brook · 2026-09-22</p>"));
}

#[tokio::test]
async fn the_second_page_lists_the_next_ones_and_links_to_its_neighbours() {
    let t = TestApp::new();
    let second = t.page("/?page=2").await;
    assert_eq!(cards(&second), notes((1..=10).rev()));
    assert!(second.contains("<a href=\"/?page=1\" rel=\"prev\">Newer</a>\n<span class=\"count\">Page 2 of 2</span>"));
    assert!(!second.contains("Older"));
    let first = t.page("/").await;
    assert!(first.contains("<span class=\"count\">Page 1 of 2</span>\n<a href=\"/?page=2\" rel=\"next\">Older</a>"));
    assert!(!first.contains("Newer"));
}

#[tokio::test]
async fn a_page_that_does_not_exist_is_not_found() {
    let t = TestApp::new();
    for path in ["/?page=3", "/?page=0", "/?page=abc"] {
        assert_eq!(t.get(path).await.0, StatusCode::NOT_FOUND, "{path}");
    }
}

#[tokio::test]
async fn a_card_shows_its_three_tags_in_order_of_tag_id() {
    let page = TestApp::new().page("/").await;
    assert!(page.contains(
        "<p>Summary of note 29.</p>\n<ul class=\"tags\">\n<li><a href=\"/tags/bicycles\">Bicycles</a></li>\n<li><a href=\"/tags/cartography\">Cartography</a></li>\n<li><a href=\"/tags/design\">Design</a></li>\n</ul>"
    ));
    assert!(page.contains(
        "<p>Summary of note 28.</p>\n<ul class=\"tags\">\n<li><a href=\"/tags/architecture\">Architecture</a></li>\n<li><a href=\"/tags/bicycles\">Bicycles</a></li>\n<li><a href=\"/tags/cartography\">Cartography</a></li>\n</ul>"
    ));
}

#[tokio::test]
async fn the_article_page_has_the_title_author_date_tags_and_bio() {
    let page = TestApp::new().page("/articles/note-28").await;
    assert!(page.contains("<h1>Brisk notes, part 28</h1>\n<p class=\"meta\">Ada Archer · 2026-09-22</p>"));
    assert!(page.contains(
        "<ul class=\"tags\">\n<li><a href=\"/tags/architecture\">Architecture</a></li>\n<li><a href=\"/tags/bicycles\">Bicycles</a></li>\n<li><a href=\"/tags/cartography\">Cartography</a></li>\n</ul>"
    ));
    assert!(page.contains("<aside class=\"bio\">\n<strong>Ada Archer</strong>\n<p>Writes about maps &#38; bridges.</p>\n</aside>"));
}

#[tokio::test]
async fn each_paragraph_of_the_body_is_in_its_own_p() {
    let page = TestApp::new().page("/articles/note-28").await;
    assert!(page.contains("</ul>\n<p>First paragraph of note 28.</p>\n<p>Second paragraph.</p>\n<p>Third paragraph.</p>\n</article>"));
}

#[tokio::test]
async fn a_title_and_a_paragraph_are_escaped_on_the_article_page_and_on_a_card() {
    let t = TestApp::new();
    let article = t.page("/articles/note-30").await;
    assert!(article.contains("<h1>Brisk R&#38;D &#60;notes&#62; &#34;part 30&#34;</h1>"));
    assert!(article.contains("<title>Brisk R&#38;D &#60;notes&#62; &#34;part 30&#34; | Field Notes</title>"));
    assert!(article.contains("<p>Costs &#38; benefits: 3 &#60; 5 &#62; 2, as &#34;they&#34; say.</p>"));
    let home = t.page("/").await;
    assert!(home.contains("<h2><a href=\"/articles/note-30\">Brisk R&#38;D &#60;notes&#62; &#34;part 30&#34;</a></h2>"));
    assert!(!home.contains("<notes>") && !article.contains("<notes>"));
}

#[tokio::test]
async fn more_by_lists_five_other_articles_of_the_author_newest_first() {
    let t = TestApp::new();
    let page = t.page("/articles/note-28").await;
    let more = page.split("<h2>More by Ada Archer</h2>").nth(1).unwrap();
    let slugs: Vec<&str> = more.split("<li><a href=\"/articles/").skip(1).map(|rest| rest.split('"').next().unwrap()).collect();
    assert_eq!(slugs, notes([25, 22, 19, 16, 13]));
    assert!(more.contains("<li><a href=\"/articles/note-25\">Brisk notes, part 25</a></li>"));
    // The newest of the author leaves itself out and still shows five.
    let newest = t.page("/articles/note-30").await;
    let more = newest.split("<h2>More by Cleo Castell</h2>").nth(1).unwrap();
    assert_eq!(more.matches("<li>").count(), 5);
    assert!(!more.contains("note-30"));
}

#[tokio::test]
async fn an_article_that_does_not_exist_is_not_found_in_the_layout() {
    let (status, page) = TestApp::new().get("/articles/note-31").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(page.contains("<title>Not found | Field Notes</title>"));
    assert!(page.contains("<a class=\"site-name\" href=\"/\">Field Notes</a>") && page.contains("<footer class=\"site-footer\">"));
}

#[tokio::test]
async fn the_tag_page_lists_only_that_tags_articles_with_their_count() {
    let t = TestApp::new();
    let first = t.page("/tags/architecture").await;
    assert!(first.contains("<h1>Architecture</h1>\n<p class=\"meta\">22 articles</p>"));
    let tagged: Vec<i64> = (1..=30).rev().filter(|n| (0..3).any(|k| (n + k) % 4 == 0)).collect();
    assert_eq!(tagged.len(), 22);
    assert_eq!(cards(&first), notes(tagged[..20].iter().copied()));
    assert!(first.contains("<span class=\"count\">Page 1 of 2</span>\n<a href=\"/tags/architecture?page=2\" rel=\"next\">Older</a>"));
    let second = t.page("/tags/architecture?page=2").await;
    assert_eq!(cards(&second), notes(tagged[20..].iter().copied()));
    assert!(second.contains("<a href=\"/tags/architecture?page=1\" rel=\"prev\">Newer</a>"));
    assert_eq!(t.get("/tags/zoology").await.0, StatusCode::NOT_FOUND);
    assert_eq!(t.get("/tags/architecture?page=3").await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn the_search_finds_titles_by_prefix_whatever_the_case_in_order_of_title() {
    let t = TestApp::new();
    let page = t.page("/search?q=AMBer%20n").await;
    assert!(page.contains("<h1>Search: amber n</h1>"));
    // In order of title, which is the order of the text: part 1, part 10, part 11 ... and no more than 20 of the 24.
    assert_eq!(cards(&page), notes([1, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 2, 20, 21, 22, 23, 24, 3, 4, 5]));
    assert_eq!(cards(&t.page("/search?q=bri").await).len(), 6);
}

#[tokio::test]
async fn a_search_without_a_match_says_so_and_a_bad_q_is_invalid() {
    let t = TestApp::new();
    let page = t.page("/search?q=zonal").await;
    assert!(page.contains("<h1>Search: zonal</h1>\n<p class=\"empty\">No articles.</p>"));
    for path in ["/search", "/search?q=", "/search?q=%20%20", "/search?q=amb%25"] {
        let (status, page) = t.get(path).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{path}");
        assert!(page.contains("<title>Invalid | Field Notes</title>"));
    }
}

#[tokio::test]
async fn every_kind_of_page_has_the_layout_and_its_own_title() {
    let t = TestApp::new();
    for (path, title) in [
        ("/", "Field Notes"),
        ("/?page=2", "Field Notes, page 2"),
        ("/articles/note-28", "Brisk notes, part 28 | Field Notes"),
        ("/tags/design", "Design | Field Notes"),
        ("/search?q=amb", "Search: amb | Field Notes"),
    ] {
        let page = t.page(path).await;
        assert!(page.contains(&format!("<title>{title}</title>")), "{path}");
        assert!(page.contains("<link rel=\"stylesheet\" href=\"/assets/site.css\">"), "{path}");
        assert!(page.contains("<a class=\"site-name\" href=\"/\">Field Notes</a>"), "{path}");
        for tag in ["Architecture", "Bicycles", "Cartography", "Design", "Economics"] {
            assert!(page.contains(&format!("<a href=\"/tags/{}\">{tag}</a>", tag.to_lowercase())), "{path}: {tag}");
        }
        assert!(
            page.contains(
                "<form action=\"/search\" method=\"get\"><input type=\"text\" name=\"q\" aria-label=\"Search articles\"> <button>Search</button></form>"
            ),
            "{path}"
        );
        assert!(page.contains("Field Notes: a made-up site for measuring web frameworks."), "{path}");
    }
    // The stylesheet the pages link is the shared one, unchanged.
    let (status, css) = t.get("/assets/site.css").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(css, include_str!("../../site.css"));
}
