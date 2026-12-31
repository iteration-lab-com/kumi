ENV["RAILS_ENV"] ||= "test"
require_relative "../config/environment"
require "rails/test_help"

module ActiveSupport
  class TestCase
    # Run tests in parallel with specified workers
    parallelize(workers: :number_of_processors)

    # Setup all fixtures in test/fixtures/*.yml for all tests in alphabetical order.
    fixtures :all
    set_fixture_class ledger: LedgerEntry

    # Add more helper methods to be used by all tests here...

    # The headers of a request by the user with this id (nil: signed out).
    def as(user_id)
      { "Accept" => "application/json" }.merge(user_id ? { "x-kumi-actor" => "#{user_id}:user" } : {})
    end
  end
end
