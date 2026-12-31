<?php

namespace App\Models;

use Illuminate\Database\Eloquent\Attributes\Scope;
use Illuminate\Database\Eloquent\Builder;
use Illuminate\Database\Eloquent\Model;
use Illuminate\Database\Eloquent\Relations\BelongsTo;

class Task extends Model
{
    public const STATUSES = ['todo', 'doing', 'done'];

    public $timestamps = false;

    protected $fillable = ['status', 'title'];

    public function board(): BelongsTo
    {
        return $this->belongsTo(Board::class);
    }

    /**
     * The columns a board shows of a task, with the assignee's name joined in.
     */
    #[Scope]
    protected function withAssignee(Builder $query): void
    {
        $query->join('users', 'users.id', '=', 'tasks.assignee_id')
            ->select('tasks.id', 'tasks.status', 'tasks.title', 'users.name as assignee_name');
    }
}
