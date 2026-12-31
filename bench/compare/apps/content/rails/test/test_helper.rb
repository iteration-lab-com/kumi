ENV["RAILS_ENV"] ||= "test"
require_relative "../config/environment"
require "rails/test_help"

module ActiveSupport
  class TestCase
    # Run tests in parallel with specified workers
    parallelize(workers: :number_of_processors)

    # Setup all fixtures in test/fixtures/*.yml for all tests in alphabetical order.
    fixtures :all

    # Add more helper methods to be used by all tests here...

    # The slugs of the cards on the page, in the order they appear.
    def card_slugs
      css_select("article.card h2 a").map { |link| link["href"].delete_prefix("/articles/") }
    end

    def notes(numbers)
      numbers.map { |n| "note-#{n}" }
    end

    # One link matching the selector, going to `href` and saying `text`.
    def assert_link(selector, href, text)
      assert_equal [ [ href, text ] ], css_select(selector).map { |a| [ a["href"], a.text ] }
    end

    # The text of an element with white space squashed.
    def text_of(selector)
      css_select(selector).map { |element| element.text.squish }
    end
  end
end
