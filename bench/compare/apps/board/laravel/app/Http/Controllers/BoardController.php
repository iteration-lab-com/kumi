<?php

namespace App\Http\Controllers;

use App\Models\Board;
use App\Models\Task;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;
use Illuminate\View\View;

class BoardController extends Controller
{
    /**
     * A board with its tasks, as JSON or as the page that follows its changes.
     */
    public function show(Request $request, int $id): JsonResponse|View
    {
        $board = Board::findOrFail($id);
        $tasks = $board->tasks()->withAssignee()->oldest('tasks.id')->get();

        if ($request->expectsJson()) {
            return $this->json(['board' => $board, 'tasks' => $tasks]);
        }

        return view('boards.show', ['board' => $board, 'columns' => $tasks->groupBy('status'), 'statuses' => Task::STATUSES]);
    }
}
