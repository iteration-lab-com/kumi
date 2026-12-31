require "test_helper"

class LinesControllerTest < ActionDispatch::IntegrationTest
  test "adding a line returns the new line id and updates the stored total" do
    post invoice_lines_path(1), params: { description: "  Test  ", quantity: 3, unit_price: 12050 }, as: :json, headers: as(users(:ada))
    assert_response :ok
    line = Line.order(:id).last
    assert_equal({ "id" => 1, "line_id" => line.id, "total" => 189600 }, response.parsed_body)
    assert_equal %w[ id line_id total ], response.parsed_body.keys
    assert_equal 189600, invoices(:sent).reload.total
    assert_equal "Test", line.description
  end

  test "adding a line to another user's invoice is not found and changes nothing" do
    assert_no_difference -> { Line.count } do
      post invoice_lines_path(2), params: { description: "Test", quantity: 1, unit_price: 100 }, as: :json, headers: as(users(:ada))
    end
    assert_response :not_found
    assert_equal "not_found", response.parsed_body["error"]
    assert_equal 500, invoices(:of_grace).reload.total
  end

  test "a blank description, a zero quantity and a negative price are each rejected" do
    [
      { description: "   ", quantity: 1, unit_price: 100 },
      { description: "Test", quantity: 0, unit_price: 100 },
      { description: "Test", quantity: 1, unit_price: -1 }
    ].each do |body|
      assert_no_difference -> { Line.count } do
        post invoice_lines_path(1), params: body, as: :json, headers: as(users(:ada))
      end
      assert_response :unprocessable_content, body.inspect
      assert_equal "invalid", response.parsed_body["error"]
    end
  end

  test "a failure after the insert leaves no line and the old total" do
    Line.connection.execute("CREATE TRIGGER total_fails BEFORE UPDATE ON invoices BEGIN SELECT RAISE(ABORT, 'forced by the test'); END")
    assert_no_difference -> { Line.count } do
      assert_raises ActiveRecord::StatementInvalid do
        post invoice_lines_path(1), params: { description: "Test", quantity: 1, unit_price: 100 }, as: :json, headers: as(users(:ada))
      end
    end
    assert_equal 153450, invoices(:sent).reload.total
  end
end
