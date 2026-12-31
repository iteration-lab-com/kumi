require "test_helper"

class ArticlesControllerTest < ActionDispatch::IntegrationTest
  test "the first page lists the 20 newest articles in order, each with its author, date, summary and link" do
    get root_path
    assert_response :ok
    assert_equal notes(30.downto(11)), card_slugs
    assert_select "article.card:nth-of-type(2)" do
      assert_select "h2 a[href='/articles/note-29']", "Brisk notes, part 29"
      assert_select "p.meta", "Ben Brook · 2026-09-22"
      assert_select "p", "Summary of note 29."
    end
  end

  test "the second page lists the next ones; Newer and Older point to the right pages and the first page has no Newer" do
    get root_path(page: 2)
    assert_response :ok
    assert_equal notes(10.downto(1)), card_slugs
    assert_link "nav.pages a[rel=prev]", "/?page=1", "Newer"
    assert_select "nav.pages .count", "Page 2 of 2"
    assert_select "nav.pages a", text: "Older", count: 0

    get root_path
    assert_link "nav.pages a[rel=next]", "/?page=2", "Older"
    assert_select "nav.pages .count", "Page 1 of 2"
    assert_select "nav.pages a", text: "Newer", count: 0
  end

  test "a page past the last, page 0 and page=abc are each 404" do
    [ "3", "0", "abc" ].each do |page|
      get root_path(page: page)
      assert_response :not_found, "page=#{page}"
    end
  end

  test "a card shows the article's three tags as links in order of tag id" do
    get root_path
    assert_select "article.card:nth-of-type(2) ul.tags a" do |links|
      assert_equal [ [ "/tags/bicycles", "Bicycles" ], [ "/tags/cartography", "Cartography" ], [ "/tags/design", "Design" ] ], links.map { |a| [ a["href"], a.text ] }
    end
    assert_select "article.card:nth-of-type(3) ul.tags a" do |links|
      assert_equal %w[ Architecture Bicycles Cartography ], links.map(&:text)
    end
  end

  test "the article page has the title, author, date, tags and bio" do
    get article_path("note-28")
    assert_response :ok
    assert_select "article h1", "Brisk notes, part 28"
    assert_select "article p.meta", "Ada Archer · 2026-09-22"
    assert_equal [ [ "/tags/architecture", "Architecture" ], [ "/tags/bicycles", "Bicycles" ], [ "/tags/cartography", "Cartography" ] ],
      css_select("article ul.tags a").map { |a| [ a["href"], a.text ] }
    assert_select "aside.bio strong", "Ada Archer"
    assert_select "aside.bio p", "Writes about maps & bridges."
  end

  test "the article page renders each paragraph of the body in its own p" do
    get article_path("note-28")
    assert_equal [ "First paragraph of note 28.", "Second paragraph.", "Third paragraph." ], text_of("article > p:not(.meta)")
  end

  test "a title and a paragraph with <, & and a quote are escaped, on the article page and on a card" do
    get article_path("note-30")
    assert_includes response.body, "<h1>Brisk R&amp;D &lt;notes&gt; &quot;part 30&quot;</h1>"
    assert_includes response.body, "<title>Brisk R&amp;D &lt;notes&gt; &quot;part 30&quot; | Field Notes</title>"
    assert_includes response.body, "<p>Costs &amp; benefits: 3 &lt; 5 &gt; 2, as &quot;they&quot; say.</p>"
    assert_not_includes response.body, "<notes>"

    get root_path
    assert_includes response.body, '<a href="/articles/note-30">Brisk R&amp;D &lt;notes&gt; &quot;part 30&quot;</a>'
    assert_not_includes response.body, "<notes>"
  end

  test "More by lists at most five other articles of the same author, newest first, and never the article itself" do
    get article_path("note-28")
    assert_select "h2", "More by Ada Archer"
    assert_equal [ [ "/articles/note-25", "Brisk notes, part 25" ], [ "/articles/note-22", "Amber notes, part 22" ], [ "/articles/note-19", "Amber notes, part 19" ],
      [ "/articles/note-16", "Amber notes, part 16" ], [ "/articles/note-13", "Amber notes, part 13" ] ], css_select("ul.more a").map { |a| [ a["href"], a.text ] }

    get article_path("note-30")
    assert_select "h2", "More by Cleo Castell"
    assert_equal notes([ 27, 24, 21, 18, 15 ]), css_select("ul.more a").map { |a| a["href"].delete_prefix("/articles/") }
  end

  test "an article that does not exist is 404, in the layout" do
    get article_path("note-31")
    assert_response :not_found
    assert_select "title", "Not found | Field Notes"
    assert_select "header.site-header a.site-name[href='/']", "Field Notes"
    assert_select "footer.site-footer"
  end

  test "every kind of page has the header with its five links and the search form, the footer, the stylesheet link and its own title" do
    {
      root_path => "Field Notes",
      root_path(page: 2) => "Field Notes, page 2",
      article_path("note-28") => "Brisk notes, part 28 | Field Notes",
      tag_path("design") => "Design | Field Notes",
      search_path(q: "amb") => "Search: amb | Field Notes"
    }.each do |path, title|
      get path
      assert_response :ok, path
      assert_select "title", title
      assert_select "link[rel=stylesheet][href^='/assets/site-'][href$='.css']"
      assert_select "header.site-header a.site-name[href='/']", "Field Notes"
      assert_equal %w[ architecture bicycles cartography design economics ].map { |slug| [ "/tags/#{slug}", slug.capitalize ] },
        css_select("header.site-header nav a").map { |a| [ a["href"], a.text ] }
      assert_select "header.site-header form[action='/search'][method=get]" do
        assert_select "input[type=text][name=q]:not([value])"
        assert_select "button", "Search"
      end
      assert_select "footer.site-footer", "Field Notes: a made-up site for measuring web frameworks."
    end
  end

  test "the stylesheet the pages link is the shared one, unchanged" do
    assert_equal Rails.root.join("../site.css").read, Rails.root.join("app/assets/stylesheets/site.css").read
  end
end
