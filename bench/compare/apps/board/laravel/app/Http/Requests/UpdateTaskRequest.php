<?php

namespace App\Http\Requests;

use App\Models\Task;
use Illuminate\Foundation\Http\FormRequest;
use Illuminate\Validation\Rule;

class UpdateTaskRequest extends FormRequest
{
    private const MAX_TITLE = 200; // bench-edit

    /**
     * A change gives a status, a title or both. A field that is given must be valid whatever the
     * other one is: a blank title arrives as null (TrimStrings and ConvertEmptyStringsToNull are
     * global middleware), which is not a string.
     *
     * @return array<string, list<mixed>>
     */
    public function rules(): array
    {
        return [
            'status' => ['required_without:title', 'string', Rule::in(Task::STATUSES)],
            'title' => ['required_without:status', 'string', 'max:'.self::MAX_TITLE],
        ];
    }
}
