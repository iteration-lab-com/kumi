<?php

namespace App\Http\Controllers;

use Illuminate\Http\JsonResponse;

abstract class Controller
{
    /**
     * A JSON answer with `/` and characters beyond ASCII written as they are, as the SPEC gives
     * its bytes. (Laravel's default writes them escaped, `\/` and `\u00e9`: equal JSON, other bytes.)
     */
    protected function json(mixed $data): JsonResponse
    {
        return response()->json($data, options: JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE);
    }
}
