require "test_helper"

class TicketsControllerTest < ActionDispatch::IntegrationTest
  test "agents list the organization's tickets, customers their own, newest first" do
    get tickets_path, headers: as(users(:grace))
    assert_response :ok
    assert_equal [ 3, 2, 1 ], listed_ids
    assert_equal(
      { "id" => 2, "subject" => "Wrong amount", "status" => "open", "priority" => "low", "customer_name" => "Dora", "assignee_name" => nil, "created_at" => 1790000002000 },
      response.parsed_body["tickets"].second
    )
    get tickets_path, headers: as(users(:carl))
    assert_equal [ 3, 1 ], listed_ids
    get tickets_path(status: "open", limit: 1), headers: as(users(:ada))
    assert_equal [ 2 ], listed_ids
  end

  test "the list rejects bad filters and callers without a role here" do
    [ { limit: 0 }, { limit: 101 }, { limit: "x" }, { status: "lost" } ].each do |query|
      get tickets_path(query), headers: as(users(:grace))
      assert_response :unprocessable_content, query.inspect
    end
    get tickets_path, headers: as(nil)
    assert_response :unauthorized
    get tickets_path, headers: as(users(:grace), role: "auditor")
    assert_response :forbidden
  end

  test "a ticket has its replies in order, and internal notes only for agents" do
    get ticket_path(1), headers: as(users(:alan))
    assert_response :ok
    assert_equal "Grace", response.parsed_body["ticket"]["assignee_name"]
    assert_equal [ [ 1, false ], [ 2, true ], [ 3, false ] ], response.parsed_body["replies"].pluck("id", "internal")
    get ticket_path(1), headers: as(users(:carl))
    assert_equal [ 1, 3 ], response.parsed_body["replies"].pluck("id")
  end

  test "the ticket page escapes text and marks notes" do
    get ticket_path(1), headers: as(users(:grace), accept: "text/html")
    assert_response :ok
    [ "Ticket #1: Cannot sign in", "Carl &lt;Ltd&gt;", "The page says &lt;no&gt;.", "Seen before.", "internal note" ].each { |part| assert_includes response.body, part }
    get ticket_path(1), headers: as(users(:carl), accept: "text/html")
    assert_not_includes response.body, "Seen before."
  end

  test "tickets of others are not found" do
    [ [ 1, :dora ], [ 4, :grace ], [ 99, :grace ] ].each do |id, user|
      get ticket_path(id), headers: as(users(user))
      assert_response :not_found
      assert_equal "not_found", response.parsed_body["error"]
    end
  end

  test "a customer writes a ticket" do
    post tickets_path, params: { subject: "  Late parcel ", body: " Still not here. " }, as: :json, headers: as(users(:carl))
    assert_response :created
    ticket = Ticket.order(:id).last
    assert_equal({ "id" => ticket.id, "status" => "open", "priority" => "normal" }, response.parsed_body)
    assert_equal [ 1, 4, nil, "Late parcel", "Still not here." ], [ ticket.org_id, ticket.customer_id, ticket.assignee_id, ticket.subject, ticket.body ]
    assert_in_delta ApplicationRecord.now, ticket.created_at, 60_000
    assert_equal ticket.created_at, ticket.updated_at
  end

  test "a ticket needs a subject, a text and a known priority, and a customer" do
    [ { subject: " ", body: "x" }, { subject: "x" }, { subject: "x", body: "x", priority: "asap" }, { subject: 5, body: "x" } ].each do |body|
      assert_no_difference -> { Ticket.count } do
        post tickets_path, params: body, as: :json, headers: as(users(:carl))
      end
      assert_response :unprocessable_content, body.inspect
    end
    post tickets_path, params: { subject: "x", body: "x" }, as: :json, headers: as(users(:grace))
    assert_response :forbidden
  end

  private
    def listed_ids = response.parsed_body["tickets"].pluck("id")
end
