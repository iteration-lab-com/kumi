require "test_helper"

class PingControllerTest < ActionDispatch::IntegrationTest
  test "ping answers without a caller" do
    get ping_path, headers: as(nil)
    assert_response :ok
    assert_equal '{"ok":true}', response.body
  end

  test "a signed-out caller gets 401" do
    post "/g00/s000/1", params: { amount: 50, note: "a" }, as: :json, headers: as(nil)
    assert_response :unauthorized
    assert_equal "unauthorized", response.parsed_body["error"]
  end
end
