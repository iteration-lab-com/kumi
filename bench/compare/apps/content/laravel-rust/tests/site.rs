//! The fourteen tests of ../SPEC.md. Each runs on a database of its own, in memory, built from the migration,
//! that holds the rows of `seeders::site`.
use laravel::testing::prelude::*;

/// A page that must be there, as text.
async fn page(app: &Application, path: &str) -> String {
    let response = app.get(path).header("accept", "text/html").await;
    response.assert_ok();
    response.text().to_string()
}

/// The slugs of the cards on a page, in the order they appear.
fn cards(page: &str) -> Vec<&str> {
    page.split("<h2><a href=\"/articles/").skip(1).map(|rest| rest.split('"').next().unwrap()).collect()
}

fn notes(numbers: impl IntoIterator<Item = i64>) -> Vec<String> {
    numbers.into_iter().map(|n| format!("note-{n}")).collect()
}

#[laravel::test]
async fn ping_answers(app: Application) {
    let response = app.get("/ping").header("accept", "application/json").await;

    response.assert_ok();
    assert_eq!(response.text(), r#"{"ok":true}"#);
}

#[laravel::test]
async fn the_first_page_lists_the_20_newest_articles_in_order(app: Application) {
    let page = page(&app, "/").await;

    assert_eq!(cards(&page), notes((11..=30).rev()));
    assert!(page.contains(
        "<h2><a href=\"/articles/note-29\">Brisk notes, part 29</a></h2>\n<p class=\"meta\">Ben Brook · 2026-09-22</p>\n<p>Summary of note 29.</p>"
    ));
    assert!(page.contains("<h2><a href=\"/articles/note-11\">Amber notes, part 11</a></h2>\n<p class=\"meta\">Ben Brook · 2026-09-22</p>"));
}

#[laravel::test]
async fn the_second_page_lists_the_next_ones_and_links_to_its_neighbours(app: Application) {
    let second = page(&app, "/?page=2").await;
    assert_eq!(cards(&second), notes((1..=10).rev()));
    assert!(second.contains("<a href=\"/?page=1\" rel=\"prev\">Newer</a>\n<span class=\"count\">Page 2 of 2</span>"));
    assert!(!second.contains("Older"));

    let first = page(&app, "/").await;
    assert!(first.contains("<span class=\"count\">Page 1 of 2</span>\n<a href=\"/?page=2\" rel=\"next\">Older</a>"));
    assert!(!first.contains("Newer"));
}

#[laravel::test]
async fn a_page_that_does_not_exist_is_not_found(app: Application) {
    for path in ["/?page=3", "/?page=0", "/?page=abc"] {
        app.get(path).header("accept", "text/html").await.assert_not_found();
    }
}

#[laravel::test]
async fn a_card_shows_its_three_tags_in_order_of_tag_id(app: Application) {
    app.get("/")
        .await
        .assert_see_html(
            "<p>Summary of note 29.</p>\n<ul class=\"tags\">\n<li><a href=\"/tags/bicycles\">Bicycles</a></li>\n<li><a href=\"/tags/cartography\">Cartography</a></li>\n<li><a href=\"/tags/design\">Design</a></li>\n</ul>",
        )
        .assert_see_html(
            "<p>Summary of note 28.</p>\n<ul class=\"tags\">\n<li><a href=\"/tags/architecture\">Architecture</a></li>\n<li><a href=\"/tags/bicycles\">Bicycles</a></li>\n<li><a href=\"/tags/cartography\">Cartography</a></li>\n</ul>",
        );
}

#[laravel::test]
async fn the_article_page_has_the_title_author_date_tags_and_bio(app: Application) {
    app.get("/articles/note-28")
        .await
        .assert_ok()
        .assert_see_html("<h1>Brisk notes, part 28</h1>\n<p class=\"meta\">Ada Archer · 2026-09-22</p>")
        .assert_see_html(
            "<ul class=\"tags\">\n<li><a href=\"/tags/architecture\">Architecture</a></li>\n<li><a href=\"/tags/bicycles\">Bicycles</a></li>\n<li><a href=\"/tags/cartography\">Cartography</a></li>\n</ul>",
        )
        .assert_see_html("<aside class=\"bio\">\n<strong>Ada Archer</strong>")
        .assert_see("Writes about maps & bridges.");
}

#[laravel::test]
async fn each_paragraph_of_the_body_is_in_its_own_p(app: Application) {
    app.get("/articles/note-28")
        .await
        .assert_see_html("</ul>\n<p>First paragraph of note 28.</p>\n<p>Second paragraph.</p>\n<p>Third paragraph.</p>\n</article>");
}

#[laravel::test]
async fn a_title_and_a_paragraph_are_escaped_on_the_article_page_and_on_a_card(app: Application) {
    app.get("/articles/note-30")
        .await
        .assert_ok()
        .assert_see("Brisk R&D <notes> \"part 30\" | Field Notes")
        .assert_see("Costs & benefits: 3 < 5 > 2, as \"they\" say.")
        .assert_dont_see_html("<notes>")
        .assert_dont_see_html("R&D ")
        .assert_dont_see_html("3 < 5");
    app.get("/").await.assert_ok().assert_see("Brisk R&D <notes> \"part 30\"").assert_dont_see_html("<notes>").assert_dont_see_html("R&D ");
}

#[laravel::test]
async fn more_by_lists_five_other_articles_of_the_author_newest_first(app: Application) {
    let page_28 = page(&app, "/articles/note-28").await;
    let more = page_28.split("<h2>More by Ada Archer</h2>").nth(1).unwrap();
    let slugs: Vec<&str> = more.split("<li><a href=\"/articles/").skip(1).map(|rest| rest.split('"').next().unwrap()).collect();
    assert_eq!(slugs, notes([25, 22, 19, 16, 13]));
    assert!(more.contains("<li><a href=\"/articles/note-25\">Brisk notes, part 25</a></li>"));

    // The newest of the author leaves itself out and still shows five.
    let newest = page(&app, "/articles/note-30").await;
    let more = newest.split("<h2>More by Cleo Castell</h2>").nth(1).unwrap();
    assert_eq!(more.matches("<li>").count(), 5);
    assert!(!more.contains("note-30"));
}

#[laravel::test]
async fn an_article_that_does_not_exist_is_not_found_in_the_layout(app: Application) {
    app.get("/articles/note-31")
        .header("accept", "text/html")
        .await
        .assert_not_found()
        .assert_see_html("<title>Not found | Field Notes</title>")
        .assert_see_html("<a class=\"site-name\" href=\"/\">Field Notes</a>")
        .assert_see_html("<footer class=\"site-footer\">");
}

#[laravel::test]
async fn the_tag_page_lists_only_that_tags_articles_with_their_count(app: Application) {
    let tagged: Vec<i64> = (1..=30).rev().filter(|n| (0..3).any(|k| (n + k) % 4 == 0)).collect();
    assert_eq!(tagged.len(), 22);

    let first = page(&app, "/tags/architecture").await;
    assert!(first.contains("<h1>Architecture</h1>\n<p class=\"meta\">22 articles</p>"));
    assert_eq!(cards(&first), notes(tagged[..20].iter().copied()));
    assert!(first.contains("<span class=\"count\">Page 1 of 2</span>\n<a href=\"/tags/architecture?page=2\" rel=\"next\">Older</a>"));

    let second = page(&app, "/tags/architecture?page=2").await;
    assert_eq!(cards(&second), notes(tagged[20..].iter().copied()));
    assert!(second.contains("<a href=\"/tags/architecture?page=1\" rel=\"prev\">Newer</a>"));

    app.get("/tags/zoology").header("accept", "text/html").await.assert_not_found();
    app.get("/tags/architecture?page=3").header("accept", "text/html").await.assert_not_found();
}

#[laravel::test]
async fn the_search_finds_titles_by_prefix_whatever_the_case_in_order_of_title(app: Application) {
    let found = page(&app, "/search?q=AMBer%20n").await;
    assert!(found.contains("<h1>Search: amber n</h1>"));
    // In order of title, which is the order of the text: part 1, part 10, part 11 ... and no more than 20 of the 24.
    assert_eq!(cards(&found), notes([1, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 2, 20, 21, 22, 23, 24, 3, 4, 5]));
    assert_eq!(cards(&page(&app, "/search?q=bri").await).len(), 6);
}

#[laravel::test]
async fn a_search_without_a_match_says_so_and_a_bad_q_is_invalid(app: Application) {
    app.get("/search?q=zonal").await.assert_ok().assert_see_html("<h1>Search: zonal</h1>\n<p class=\"empty\">No articles.</p>");

    for path in ["/search", "/search?q=", "/search?q=%20%20", "/search?q=amb%25"] {
        app.get(path).header("accept", "text/html").await.assert_unprocessable().assert_see_html("<title>Invalid | Field Notes</title>");
    }
}

#[laravel::test]
async fn every_kind_of_page_has_the_layout_and_its_own_title(app: Application) {
    for (path, title) in [
        ("/", "Field Notes"),
        ("/?page=2", "Field Notes, page 2"),
        ("/articles/note-28", "Brisk notes, part 28 | Field Notes"),
        ("/tags/design", "Design | Field Notes"),
        ("/search?q=amb", "Search: amb | Field Notes"),
    ] {
        let page = page(&app, path).await;
        assert!(page.contains(&format!("<title>{title}</title>")), "{path}");
        assert!(page.contains("<link rel=\"stylesheet\" href=\"/site.css\">"), "{path}");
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
    let css = app.get("/site.css").await;
    css.assert_ok();
    assert_eq!(css.text(), include_str!("../../site.css"));
}
