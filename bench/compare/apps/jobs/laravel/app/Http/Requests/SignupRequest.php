<?php

namespace App\Http\Requests;

use Illuminate\Foundation\Http\FormRequest;
use Illuminate\Support\Str;

class SignupRequest extends FormRequest
{
    private const MAX_EMAIL = 200; // bench-edit

    private const MAX_NAME = 100;

    /**
     * The email is compared and stored in lower case. Both fields arrive trimmed (TrimStrings is a global middleware).
     */
    protected function prepareForValidation(): void
    {
        if (is_string($this->input('email'))) {
            $this->merge(['email' => Str::lower($this->input('email'))]);
        }
    }

    /**
     * The rules of a sign-up: an email with exactly one `@` and something on each side of it, and a name.
     *
     * @return array<string, list<string>>
     */
    public function rules(): array
    {
        return [
            'email' => ['required', 'string', 'min:3', 'max:'.self::MAX_EMAIL, 'regex:/\A[^@]+@[^@]+\z/'],
            'name' => ['required', 'string', 'max:'.self::MAX_NAME],
        ];
    }
}
