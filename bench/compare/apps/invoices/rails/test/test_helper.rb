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

    # The headers of a request by this user (nil: signed out).
    def as(user, accept: "application/json")
      { "Accept" => accept }.merge(user ? { "x-kumi-actor" => "#{user.id}:user" } : {})
    end
  end
end
