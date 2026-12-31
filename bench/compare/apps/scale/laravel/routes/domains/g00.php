<?php

use App\Http\Controllers\G00\S000Controller;
use App\Http\Controllers\G00\S001Controller;
use App\Http\Controllers\G00\S002Controller;
use Illuminate\Support\Facades\Route;

Route::prefix('g00')->group(function () {
    Route::post('s000/{id}', S000Controller::class)->whereNumber('id');
    Route::post('s001/{id}', S001Controller::class)->whereNumber('id');
    Route::post('s002/{id}', S002Controller::class)->whereNumber('id');
});
