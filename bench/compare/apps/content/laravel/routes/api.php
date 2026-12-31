<?php

use Illuminate\Support\Facades\Route;

// Outside the `web` group: a health check starts no session.
Route::get('/ping', fn () => response()->json(['ok' => true]));
