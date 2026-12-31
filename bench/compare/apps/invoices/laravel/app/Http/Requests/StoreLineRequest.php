<?php

namespace App\Http\Requests;

use Illuminate\Foundation\Http\FormRequest;

class StoreLineRequest extends FormRequest
{
    private const MAX_DESCRIPTION = 200;

    private const MAX_QUANTITY = 1000;

    private const MAX_UNIT_PRICE = 10000000; // bench-edit

    /**
     * The rules of a new line. The description arrives trimmed (TrimStrings is a global middleware).
     *
     * @return array<string, list<string>>
     */
    public function rules(): array
    {
        return [
            'description' => ['required', 'string', 'max:'.self::MAX_DESCRIPTION],
            'quantity' => ['required', 'integer:strict', 'between:1,'.self::MAX_QUANTITY],
            'unit_price' => ['required', 'integer:strict', 'between:0,'.self::MAX_UNIT_PRICE],
        ];
    }
}
