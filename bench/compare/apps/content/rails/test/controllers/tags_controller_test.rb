require "test_helper"

class TagsControllerTest < ActionDispatch::IntegrationTest
  test "the tag page lists only that tag's articles, newest first, with their count; its second page continues; an unknown tag is 404" do
    tagged = 30.downto(1).select { |n| 3.times.any? { |k| (n + k) % 4 == 0 } }
    assert_equal 22, tagged.size

    get tag_path("architecture")
    assert_response :ok
    assert_select "h1", "Architecture"
    assert_select "h1 + p.meta", "22 articles"
    assert_equal notes(tagged.first(20)), card_slugs
    assert_select "nav.pages .count", "Page 1 of 2"
    assert_link "nav.pages a[rel=next]", "/tags/architecture?page=2", "Older"

    get tag_path("architecture", page: 2)
    assert_response :ok
    assert_equal notes(tagged.last(2)), card_slugs
    assert_link "nav.pages a[rel=prev]", "/tags/architecture?page=1", "Newer"

    get tag_path("zoology")
    assert_response :not_found
    get tag_path("architecture", page: 3)
    assert_response :not_found
  end
end
