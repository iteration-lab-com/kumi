require "test_helper"

class SignupsControllerTest < ActionDispatch::IntegrationTest
  test "a sign-up stores the account trimmed and in lower case, not yet welcomed, and queues one welcome job without running it" do
    before = Account.now_ms
    assert_enqueued_jobs 1, only: WelcomeJob do
      post signups_path, params: { email: "  Lin@Example.COM ", name: "  Lin Clark  " }, as: :json, headers: as(nil)
    end
    assert_response :ok
    account = Account.order(:id).last
    assert_equal({ "id" => account.id }, response.parsed_body)
    assert_equal [ "lin@example.com", "Lin Clark", 0, 0 ], [ account.email, account.name, account.welcomed, account.dormant ]
    assert_equal account.created_ms, account.last_seen_ms
    assert_includes before..Account.now_ms, account.created_ms
    assert_enqueued_with job: WelcomeJob, args: [ account.id ]
    assert_no_emails
  end

  test "a sign-up with an email that is taken is 409, stores nothing and queues nothing" do
    assert_no_difference -> { Account.count } do
      assert_no_enqueued_jobs do
        post signups_path, params: { email: " ADA@example.com", name: "Another Ada" }, as: :json, headers: as(nil)
      end
    end
    assert_response :conflict
    assert_equal "taken", response.parsed_body["error"]
  end

  test "a missing name, an email without @ and a name of 101 characters are each rejected, and nothing is queued" do
    [
      { email: "lin@example.com" },
      { email: "lin.example.com", name: "Lin" },
      { email: "lin@example.com", name: "x" * 101 }
    ].each do |body|
      assert_no_difference -> { Account.count } do
        assert_no_enqueued_jobs do
          post signups_path, params: body, as: :json, headers: as(nil)
        end
      end
      assert_response :unprocessable_content, body.inspect
      assert_equal "invalid", response.parsed_body["error"]
    end
  end
end
