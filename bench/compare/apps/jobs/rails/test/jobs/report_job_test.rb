require "test_helper"

class ReportJobTest < ActiveJob::TestCase
  test "the report job sets the number of orders, their sum, done, done_ms and runs = 1" do
    before = Report.now_ms
    ReportJob.perform_now(reports(:queued).id)
    report = reports(:queued).reload
    assert_equal [ 3, 15250, "done", 1 ], [ report.orders, report.total, report.status, report.runs ]
    assert_includes before..Report.now_ms, report.done_ms
  end

  test "the report job run a second time leaves the same numbers and runs = 2" do
    2.times { ReportJob.perform_now(reports(:queued).id) }
    report = reports(:queued).reload
    assert_equal [ 3, 15250, "done", 2 ], [ report.orders, report.total, report.status, report.runs ]
  end

  test "a report job that fails after its update leaves the report queued with runs = 0" do
    Report.connection.execute("CREATE TRIGGER report_fails AFTER UPDATE ON reports BEGIN SELECT RAISE(ABORT, 'forced by the test'); END")
    assert_raises ActiveRecord::StatementInvalid do
      ReportJob.perform_now(reports(:queued).id)
    end
    report = reports(:queued).reload
    assert_equal [ "queued", 0, nil, nil, nil ], [ report.status, report.runs, report.done_ms, report.orders, report.total ]
  end
end
