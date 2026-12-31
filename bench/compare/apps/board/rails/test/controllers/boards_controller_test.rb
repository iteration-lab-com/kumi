require "test_helper"

class BoardsControllerTest < ActionDispatch::IntegrationTest
  test "the board as JSON has its version and its tasks in order with the assignee's name" do
    get board_path(1), headers: as(users(:ada))
    assert_response :ok
    assert_equal({ "id" => 1, "name" => "Launch", "version" => 0 }, response.parsed_body["board"])
    assert_equal [
      { "id" => 1, "status" => "todo", "title" => "Write <the> plan", "assignee_name" => "Ada" },
      { "id" => 2, "status" => "doing", "title" => "Book a room", "assignee_name" => "Grace" },
      { "id" => 3, "status" => "done", "title" => "Pick a date", "assignee_name" => "Ada" }
    ], response.parsed_body["tasks"]
    assert_equal %w[ board tasks ], response.parsed_body.keys
    assert_equal %w[ id status title assignee_name ], response.parsed_body["tasks"].first.keys
  end

  test "a signed-out caller gets 401 for the page and the JSON" do
    get board_path(1), headers: as(nil, accept: "text/html")
    assert_response :unauthorized
    get board_path(1), headers: as(nil)
    assert_response :unauthorized
    assert_equal "unauthorized", response.parsed_body["error"]
  end

  test "a board that does not exist is not found" do
    get board_path(9), headers: as(users(:ada))
    assert_response :not_found
    assert_equal "not_found", response.parsed_body["error"]
    get board_path(9), headers: as(users(:ada), accept: "text/html")
    assert_response :not_found
  end

  test "the page escapes a title, has the three columns and subscribes to the board" do
    get board_path(1), headers: as(users(:ada), accept: "text/html")
    assert_response :ok
    assert_select "h1", "Launch"
    assert_select "h2", count: 3
    assert_equal %w[ todo doing done ], css_select("h2").map(&:text)
    assert_includes response.body, '<article id="task_1" class="todo"><span class="title">Write &lt;the&gt; plan</span> <span class="assignee">Ada</span></article>'
    assert_select "article", count: 3
    assert_select "turbo-cable-stream-source[channel='Turbo::StreamsChannel']", count: 1
  end
end
