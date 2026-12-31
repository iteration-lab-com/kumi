<?php

namespace App\Events;

use App\Models\Task;
use Illuminate\Broadcasting\Channel;
use Illuminate\Contracts\Broadcasting\ShouldBroadcast;
use Illuminate\Foundation\Events\Dispatchable;

class TaskChanged implements ShouldBroadcast
{
    use Dispatchable;

    public function __construct(public Task $task, public int $version) {}

    /**
     * The open pages of the task's board, and no other.
     */
    public function broadcastOn(): Channel
    {
        return new Channel('board.'.$this->task->board_id);
    }

    public function broadcastAs(): string
    {
        return 'task.changed';
    }

    /**
     * What a page needs to show the task as it is now.
     *
     * @return array{id: int, status: string, title: string, version: int}
     */
    public function broadcastWith(): array
    {
        return ['id' => $this->task->id, 'status' => $this->task->status, 'title' => $this->task->title, 'version' => $this->version];
    }
}
