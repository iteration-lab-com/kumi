require "test_helper"

class TasksControllerTest < ActionDispatch::IntegrationTest
  include ActiveJob::TestHelper

  test "changing the status returns the task and the next version" do
    post board_task_path(1, 2), params: { status: "done" }, as: :json, headers: as(users(:ada))
    assert_response :ok
    assert_equal '{"id":2,"status":"done","title":"Book a room","version":1}', response.body
    assert_equal "done", tasks(:room).reload.status
    assert_equal 1, boards(:launch).reload.version
  end

  test "changing the title stores it trimmed and leaves the status alone" do
    post board_task_path(1, 2), params: { title: "  Book two rooms  " }, as: :json, headers: as(users(:ada))
    assert_response :ok
    assert_equal "Book two rooms", response.parsed_body["title"]
    assert_equal [ "doing", "Book two rooms" ], tasks(:room).reload.values_at(:status, :title)
    assert_equal 1, boards(:launch).reload.version
  end

  test "a signed-out caller gets 401 for the change" do
    post board_task_path(1, 2), params: { status: "done" }, as: :json, headers: as(nil)
    assert_response :unauthorized
    assert_equal "doing", tasks(:room).reload.status
  end

  test "a task of another board is not found and nothing changes" do
    post board_task_path(1, 4), params: { status: "done" }, as: :json, headers: as(users(:ada))
    assert_response :not_found
    assert_equal "not_found", response.parsed_body["error"]
    assert_equal "todo", tasks(:ad).reload.status
    assert_equal [ 0, 0 ], Board.order(:id).pluck(:version)
  end

  test "an unknown status, a blank title and an empty change are each rejected" do
    [ { status: "later" }, { title: "   " }, { status: "done", title: "" }, {}, { status: 3 } ].each do |body|
      post board_task_path(1, 1), params: body, as: :json, headers: as(users(:ada))
      assert_response :unprocessable_content, body.inspect
      assert_equal "invalid", response.parsed_body["error"]
    end
    assert_equal [ "todo", "Write <the> plan" ], tasks(:plan).reload.values_at(:status, :title)
    assert_equal 0, boards(:launch).reload.version
  end

  test "a change is delivered to the pages of that board" do
    streams = capture_turbo_stream_broadcasts(boards(:launch)) do
      perform_enqueued_jobs do
        post board_task_path(1, 2), params: { title: "Book two rooms" }, as: :json, headers: as(users(:ada))
      end
    end
    assert_equal [ [ "replace", "task_2" ] ], streams.map { |stream| [ stream["action"], stream["target"] ] }
    assert_includes streams.first.to_html, '<article id="task_2" class="doing"><span class="title">Book two rooms</span> <span class="assignee">Grace</span></article>'
  end

  test "a change is not delivered to the pages of another board" do
    assert_no_turbo_stream_broadcasts boards(:hiring) do
      perform_enqueued_jobs do
        post board_task_path(1, 2), params: { title: "Book two rooms" }, as: :json, headers: as(users(:ada))
      end
    end
    assert_response :ok
  end

  test "a failure after the update leaves the task and the version and delivers nothing" do
    Board.connection.execute("CREATE TRIGGER version_fails BEFORE UPDATE ON boards BEGIN SELECT RAISE(ABORT, 'forced by the test'); END")
    assert_no_turbo_stream_broadcasts boards(:launch) do
      perform_enqueued_jobs do
        assert_raises ActiveRecord::StatementInvalid do
          post board_task_path(1, 2), params: { status: "done", title: "Changed" }, as: :json, headers: as(users(:ada))
        end
      end
    end
    assert_equal [ "doing", "Book a room" ], tasks(:room).reload.values_at(:status, :title)
    assert_equal 0, boards(:launch).reload.version
  end
end
