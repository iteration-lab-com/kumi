require "test_helper"

class ReportsControllerTest < ActionDispatch::IntegrationTest
  test "asking for a report stores it queued with runs = 0 and queues one report job" do
    before = Report.now_ms
    assert_enqueued_jobs 1, only: ReportJob do
      post account_reports_path(accounts(:ada)), as: :json, headers: as(accounts(:ada))
    end
    assert_response :ok
    report = Report.order(:id).last
    assert_equal({ "id" => report.id }, response.parsed_body)
    assert_equal [ accounts(:ada).id, "queued", 0, nil, nil, nil ], [ report.account_id, report.status, report.runs, report.done_ms, report.orders, report.total ]
    assert_includes before..Report.now_ms, report.queued_ms
    assert_enqueued_with job: ReportJob, args: [ report.id ]
  end

  test "asking for a report of another account is not found and queues nothing; a signed-out caller gets 401" do
    assert_no_difference -> { Report.count } do
      assert_no_enqueued_jobs do
        post account_reports_path(accounts(:grace)), as: :json, headers: as(accounts(:ada))
        assert_response :not_found
        assert_equal "not_found", response.parsed_body["error"]
        post account_reports_path(accounts(:ada)), as: :json, headers: as(nil)
        assert_response :unauthorized
        assert_equal "unauthorized", response.parsed_body["error"]
      end
    end
  end

  test "a report shows as queued with nulls and as done with its numbers; another account's is not found" do
    get report_path(reports(:queued)), headers: as(accounts(:ada))
    assert_response :ok
    assert_equal '{"id":1,"status":"queued","orders":null,"total":null}', response.body
    get report_path(reports(:done)), headers: as(accounts(:ada))
    assert_equal '{"id":2,"status":"done","orders":20,"total":15250}', response.body
    get report_path(reports(:of_grace)), headers: as(accounts(:ada))
    assert_response :not_found
    get report_path(reports(:queued)), headers: as(nil)
    assert_response :unauthorized
  end
end
