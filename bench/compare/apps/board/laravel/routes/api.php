<?php

use App\Http\Controllers\BoardController;
use App\Http\Controllers\TaskController;
use App\Http\Middleware\Actor;
use Illuminate\Support\Facades\Route;

Route::get('/ping', fn () => response()->json(['ok' => true]));

Route::middleware(Actor::class)->group(function () {
    Route::get('/boards/{id}', [BoardController::class, 'show'])->whereNumber('id');
    Route::post('/boards/{id}/tasks/{task}', [TaskController::class, 'update'])->whereNumber(['id', 'task']);
});
