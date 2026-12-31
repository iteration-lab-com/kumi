require "test_helper"

class SearchControllerTest < ActionDispatch::IntegrationTest
  test "the search finds titles by prefix whatever the case of q, in order of title, at most 20" do
    get search_path(q: "AMBer n")
    assert_response :ok
    assert_select "h1", "Search: amber n"
    # In order of title, which is the order of the text: part 1, part 10, part 11 ... and no more than 20 of the 24.
    assert_equal notes([ 1, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 2, 20, 21, 22, 23, 24, 3, 4, 5 ]), card_slugs

    get search_path(q: "bri")
    assert_equal 6, card_slugs.size

    # The end of the range is the last character raised by one, also when that character is the last letter.
    articles(:note_1).update!(title: "Zonal notes", title_key: "zonal notes")
    get search_path(q: "z")
    assert_equal notes([ 1 ]), card_slugs
  end

  test "a search with no match says No articles.; a missing q, an empty one and one with % in it are each 422" do
    get search_path(q: "zonal")
    assert_response :ok
    assert_select "h1", "Search: zonal"
    assert_select "p.empty", "No articles."

    [ search_path, search_path(q: ""), search_path(q: "  "), search_path(q: "amb%") ].each do |path|
      get path
      assert_response :unprocessable_content, path
      assert_select "title", "Invalid | Field Notes"
    end
  end
end
