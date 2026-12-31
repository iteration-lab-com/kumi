ENV["RAILS_ENV"] ||= "test"
require_relative "../config/environment"
require "rails/test_help"

module ActiveSupport
  class TestCase
    # Run tests in parallel with specified workers
    parallelize(workers: :number_of_processors)

    # Setup all fixtures in test/fixtures/*.yml for all tests in alphabetical order.
    fixtures :all

    # The headers of a request by this user (nil: signed out).
    def as(user, accept: "application/json", role: user&.role)
      { "Accept" => accept }.merge(user ? { "x-kumi-actor" => "#{user.id}:#{role}" } : {})
    end
  end
end
