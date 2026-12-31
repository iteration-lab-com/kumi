require "test_helper"

class RepliesControllerTest < ActionDispatch::IntegrationTest
  test "a reply is stored trimmed and moves updated_at" do
    post ticket_replies_path(1), params: { body: "  It works. " }, as: :json, headers: as(users(:carl))
    assert_response :created
    reply = Reply.order(:id).last
    assert_equal({ "id" => reply.id, "ticket_id" => 1, "internal" => false }, response.parsed_body)
    assert_equal [ 4, "It works.", false ], [ reply.author_id, reply.body, reply.internal ]
    assert_in_delta ApplicationRecord.now, tickets(:sign_in).reload.updated_at, 60_000
    post ticket_replies_path(2), params: { body: "Ask billing.", internal: true }, as: :json, headers: as(users(:grace))
    assert_equal true, response.parsed_body["internal"]
  end

  test "refused replies change nothing" do
    [
      [ 1, :carl, { body: "x", internal: true }, :forbidden ],
      [ 1, :dora, { body: "x" }, :not_found ],
      [ 4, :grace, { body: "x" }, :not_found ],
      [ 3, :carl, { body: "x" }, :conflict ],
      [ 1, :carl, { body: "  " }, :unprocessable_content ],
      [ 1, :carl, { body: "x", internal: "yes" }, :unprocessable_content ]
    ].each do |ticket, user, body, status|
      assert_no_difference -> { Reply.count } do
        post ticket_replies_path(ticket), params: body, as: :json, headers: as(users(user))
      end
      assert_response status
    end
  end
end
