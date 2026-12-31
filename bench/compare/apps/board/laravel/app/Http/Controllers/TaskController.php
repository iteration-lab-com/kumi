<?php

namespace App\Http\Controllers;

use App\Events\TaskChanged;
use App\Http\Requests\UpdateTaskRequest;
use App\Models\Board;
use App\Models\Task;
use Illuminate\Http\JsonResponse;
use Illuminate\Support\Facades\DB;

class TaskController extends Controller
{
    /**
     * Change a task's status or title and raise the board's version, in one transaction. When it
     * has committed, the change is broadcast to the open pages of the board.
     */
    public function update(UpdateTaskRequest $request, int $id, int $task): JsonResponse
    {
        [$task, $version] = DB::transaction(function () use ($request, $id, $task) {
            $task = Task::where('board_id', $id)->findOrFail($task);
            $task->update($request->validated());
            Board::whereKey($id)->increment('version');

            return [$task, Board::whereKey($id)->value('version')];
        });

        TaskChanged::dispatch($task, $version);

        return $this->json(['id' => $task->id, 'status' => $task->status, 'title' => $task->title, 'version' => $version]);
    }
}
