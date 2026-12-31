require "test_helper"

class PingControllerTest < ActionDispatch::IntegrationTest
  test "ping answers without a caller" do
    get ping_path, headers: as(nil)
    assert_response :ok
    assert_equal '{"ok":true}', response.body
  end
end
