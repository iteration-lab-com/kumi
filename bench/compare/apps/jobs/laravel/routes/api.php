<?php

use App\Http\Controllers\ReportController;
use App\Http\Controllers\SignupController;
use App\Http\Middleware\Actor;
use Illuminate\Support\Facades\Route;

Route::get('/ping', fn () => response()->json(['ok' => true]));

Route::post('/signups', [SignupController::class, 'store']);

Route::middleware(Actor::class)->group(function () {
    Route::post('/accounts/{id}/reports', [ReportController::class, 'store'])->whereNumber('id');
    Route::get('/reports/{id}', [ReportController::class, 'show'])->whereNumber('id');
});
