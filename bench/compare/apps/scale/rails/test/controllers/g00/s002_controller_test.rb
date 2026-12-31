require "test_helper"

module G00
  class S002ControllerTest < ActionDispatch::IntegrationTest
    test "adds and posts" do
      post g00_s002_path(customers(:mine)), params: { amount: 50, note: "a" }, as: :json, headers: as(7)
      assert_response :ok
      assert_equal '{"id":1,"total":150,"entries":1}', response.body
      assert_equal 150, customers(:mine).reload.amount
    end

    test "hides other owners" do
      post g00_s002_path(customers(:theirs)), params: { amount: 50, note: "a" }, as: :json, headers: as(7)
      assert_response :not_found
      assert_equal "not_found", response.parsed_body["error"]
    end

    test "rejects a zero change" do
      post g00_s002_path(customers(:mine)), params: { amount: 0, note: "a" }, as: :json, headers: as(7)
      assert_response :unprocessable_content
      assert_equal "zero_amount", response.parsed_body["error"]
    end
  end
end
