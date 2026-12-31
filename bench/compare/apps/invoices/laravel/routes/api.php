<?php

use App\Http\Controllers\InvoiceController;
use App\Http\Controllers\LineController;
use App\Http\Middleware\Actor;
use Illuminate\Support\Facades\Route;

Route::get('/ping', fn () => response()->json(['ok' => true]));

Route::middleware(Actor::class)->group(function () {
    Route::get('/invoices', [InvoiceController::class, 'index']);
    Route::get('/invoices/{id}', [InvoiceController::class, 'show'])->whereNumber('id');
    Route::post('/invoices/{id}/lines', [LineController::class, 'store'])->whereNumber('id');
});
