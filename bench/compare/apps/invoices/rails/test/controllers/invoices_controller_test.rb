require "test_helper"

class InvoicesControllerTest < ActionDispatch::IntegrationTest
  test "the invoice as JSON has the invoice, the customer and the lines with computed amounts" do
    get invoice_path(1), headers: as(users(:ada))
    assert_response :ok
    assert_equal(
      {
        "invoice" => { "id" => 1, "status" => "sent", "total" => 153450, "created_ms" => 1790000001000, "customer_name" => "Northwind <Ltd>", "customer_email" => "n@example.com" },
        "lines" => [
          { "id" => 5, "description" => "Design", "quantity" => 2, "unit_price" => 15000, "amount" => 30000 },
          { "id" => 6, "description" => "Build", "quantity" => 1, "unit_price" => 123450, "amount" => 123450 }
        ]
      },
      response.parsed_body
    )
    assert_equal %w[ id status total created_ms customer_name customer_email ], response.parsed_body["invoice"].keys
    assert_equal %w[ id description quantity unit_price amount ], response.parsed_body["lines"].first.keys
  end

  test "another user's invoice is not found" do
    get invoice_path(2), headers: as(users(:ada))
    assert_response :not_found
    assert_equal "not_found", response.parsed_body["error"]
  end

  test "a signed-out caller gets 401" do
    get invoice_path(1), headers: as(nil)
    assert_response :unauthorized
    get invoice_path(1), headers: as(nil, accept: "text/html")
    assert_response :unauthorized
    get invoices_path, headers: as(nil)
    assert_response :unauthorized
  end

  test "the invoice page escapes the customer name and shows the total as money" do
    get invoice_path(1), headers: as(users(:ada), accept: "text/html")
    assert_response :ok
    assert_includes response.body, "Northwind &lt;Ltd&gt;"
    assert_includes response.body, '<th class="num">1,534.50</th>'
    assert_includes response.body, '<td>Build</td><td class="num">1</td><td class="num">1,234.50</td><td class="num">1,234.50</td>'
  end

  test "the list returns only the caller's invoices, newest first" do
    get invoices_path, headers: as(users(:ada))
    assert_response :ok
    assert_equal(
      { "invoices" => [
        { "id" => 3, "status" => "draft", "total" => 0, "created_ms" => 1790000003000, "customer_name" => "Northwind <Ltd>" },
        { "id" => 1, "status" => "sent", "total" => 153450, "created_ms" => 1790000001000, "customer_name" => "Northwind <Ltd>" }
      ] },
      response.parsed_body
    )
    assert_equal %w[ id status total created_ms customer_name ], response.parsed_body["invoices"].first.keys
  end

  test "the list respects limit and rejects limits out of range" do
    get invoices_path(limit: 1), headers: as(users(:ada))
    assert_response :ok
    assert_equal [ 3 ], response.parsed_body["invoices"].pluck("id")
    get invoices_path(limit: 0), headers: as(users(:ada))
    assert_response :unprocessable_content
    get invoices_path(limit: 1000), headers: as(users(:ada))
    assert_response :unprocessable_content
  end
end
