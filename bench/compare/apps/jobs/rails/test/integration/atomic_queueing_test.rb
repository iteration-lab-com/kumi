require "test_helper"

# With the queue this app runs in production instead of the test adapter: Solid Queue, whose
# tables are in the app's database, so a request's rows and its job share one transaction.
class AtomicQueueingTest < ActionDispatch::IntegrationTest
  def queue_adapter_for_test
    ActiveJob::QueueAdapters::SolidQueueAdapter.new
  end

  test "a sign-up stores its account and its job" do
    assert_difference [ -> { Account.count }, -> { SolidQueue::Job.count }, -> { SolidQueue::ReadyExecution.count } ], 1 do
      post signups_path, params: { email: "lin@example.com", name: "Lin" }, as: :json, headers: as(nil)
    end
    assert_response :ok
  end

  test "a request in which a statement fails after its job was stored leaves neither the row nor the job" do
    # Queueing writes the job and then the entry that makes it ready to run: the second is made to fail.
    Account.connection.execute("CREATE TRIGGER ready_fails BEFORE INSERT ON solid_queue_ready_executions BEGIN SELECT RAISE(ABORT, 'forced by the test'); END")
    assert_no_difference [ -> { Account.count }, -> { Report.count }, -> { SolidQueue::Job.count } ] do
      assert_raises SolidQueue::Job::EnqueueError do
        post signups_path, params: { email: "lin@example.com", name: "Lin" }, as: :json, headers: as(nil)
      end
      assert_raises SolidQueue::Job::EnqueueError do
        post account_reports_path(accounts(:ada)), as: :json, headers: as(accounts(:ada))
      end
    end
  end
end
