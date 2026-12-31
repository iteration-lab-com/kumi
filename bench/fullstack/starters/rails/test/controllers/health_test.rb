require "test_helper"

class HealthTest < ActionDispatch::IntegrationTest
  test "GET /health answers 200" do
    get "/health"
    assert_response :ok
  end
end
