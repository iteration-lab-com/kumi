<?php

use App\Http\Controllers\G01\S003Controller;
use App\Http\Controllers\G01\S004Controller;
use App\Http\Controllers\G01\S005Controller;
use Illuminate\Support\Facades\Route;

Route::prefix('g01')->group(function () {
    Route::post('s003/{id}', S003Controller::class)->whereNumber('id');
    Route::post('s004/{id}', S004Controller::class)->whereNumber('id');
    Route::post('s005/{id}', S005Controller::class)->whereNumber('id');
});
