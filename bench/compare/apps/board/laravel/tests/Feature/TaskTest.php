<?php

namespace Tests\Feature;

use App\Events\TaskChanged;
use App\Models\Board;
use App\Models\Task;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Event;
use Tests\TestCase;

class TaskTest extends TestCase
{
    /**
     * Broadcasts are observed with Laravel's event fake: which event was dispatched, the channel
     * it names and what it carries. Nothing is sent to a hub in a test.
     */
    protected function setUp(): void
    {
        parent::setUp();

        Event::fake([TaskChanged::class]);
    }

    public function test_changing_the_status_returns_the_task_and_version_1_and_the_stored_row_and_version_agree(): void
    {
        $response = $this->postJson('/boards/1/tasks/1', ['status' => 'doing'], $this->as(1))->assertOk();

        $this->assertSame('{"id":1,"status":"doing","title":"Write the plan","version":1}', $response->getContent());
        $this->assertSame('doing', Task::find(1)->status);
        $this->assertSame([1, 0], [Board::find(1)->version, Board::find(2)->version]);
    }

    public function test_changing_the_title_stores_it_trimmed_and_leaves_the_status_alone(): void
    {
        $this->postJson('/boards/1/tasks/1', ['title' => '  Write a better plan  '], $this->as(1))
            ->assertOk()
            ->assertExactJson(['id' => 1, 'status' => 'todo', 'title' => 'Write a better plan', 'version' => 1]);

        $this->assertSame(['Write a better plan', 'todo'], [Task::find(1)->title, Task::find(1)->status]);
    }

    public function test_a_task_of_another_board_is_not_found_and_nothing_changes(): void
    {
        $this->postJson('/boards/1/tasks/4', ['status' => 'done'], $this->as(1))->assertNotFound()->assertExactJson(['error' => 'not_found']);

        $this->assertSame('todo', Task::find(4)->status);
        $this->assertSame([0, 0], [Board::find(1)->version, Board::find(2)->version]);
        Event::assertNotDispatched(TaskChanged::class);
    }

    public function test_an_unknown_status_a_blank_title_and_a_body_with_neither_field_are_each_rejected_and_the_version_stays(): void
    {
        foreach ([['status' => 'later'], ['title' => '   '], ['status' => 'done', 'title' => ''], ['title' => 5], []] as $body) {
            $this->postJson('/boards/1/tasks/1', $body, $this->as(1))->assertUnprocessable()->assertJsonPath('error', 'invalid');
        }

        $this->assertSame(['todo', 'Write the plan', 0], [Task::find(1)->status, Task::find(1)->title, Board::find(1)->version]);
        Event::assertNotDispatched(TaskChanged::class);
    }

    public function test_a_change_is_delivered_to_the_subscribers_of_that_board_and_the_update_contains_the_new_title(): void
    {
        $this->postJson('/boards/1/tasks/2', ['title' => 'Fix the <b> tag'], $this->as(1))->assertOk();

        Event::assertDispatchedTimes(TaskChanged::class, 1);
        Event::assertDispatched(fn (TaskChanged $event) => $event->broadcastOn()->name === 'board.1'
            && $event->broadcastAs() === 'task.changed'
            && $event->broadcastWith() === ['id' => 2, 'status' => 'doing', 'title' => 'Fix the <b> tag', 'version' => 1]);
    }

    public function test_a_change_is_not_delivered_to_a_subscriber_of_another_board(): void
    {
        $this->postJson('/boards/2/tasks/4', ['status' => 'done'], $this->as(1))->assertOk();

        // One broadcast, and the only channel it names is the changed board's.
        Event::assertDispatchedTimes(TaskChanged::class, 1);
        Event::assertDispatched(fn (TaskChanged $event) => $event->broadcastOn()->name === 'board.2');
        Event::assertNotDispatched(fn (TaskChanged $event) => $event->broadcastOn()->name === 'board.1');
    }

    public function test_a_failure_after_the_task_is_updated_leaves_the_task_and_the_version_as_they_were_and_delivers_nothing(): void
    {
        DB::statement("CREATE TRIGGER version_fails BEFORE UPDATE ON boards BEGIN SELECT RAISE(ABORT, 'forced by the test'); END");

        $this->postJson('/boards/1/tasks/1', ['status' => 'done', 'title' => 'Changed'], $this->as(1))->assertServerError();

        $this->assertSame(['todo', 'Write the plan', 0], [Task::find(1)->status, Task::find(1)->title, Board::find(1)->version]);
        Event::assertNotDispatched(TaskChanged::class);
    }
}
