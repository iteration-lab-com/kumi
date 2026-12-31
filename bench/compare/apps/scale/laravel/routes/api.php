<?php

use App\Http\Middleware\Actor;
use Illuminate\Support\Facades\Route;

Route::get('/ping', fn () => response()->json(['ok' => true]));

Route::middleware(Actor::class)->group(function () {
    // One file per domain in routes/domains/.
    require __DIR__.'/domains/g00.php';
    require __DIR__.'/domains/g01.php';
});
