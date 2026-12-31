require "test_helper"

class PingControllerTest < ActionDispatch::IntegrationTest
  test "ping answers" do
    get "/ping", headers: { "Accept" => "application/json" }
    assert_response :ok
    assert_equal '{"ok":true}', response.body
  end
end
