<?php

use Illuminate\Foundation\Application;
use Illuminate\Foundation\Configuration\Exceptions;
use Illuminate\Foundation\Configuration\Middleware;
use Illuminate\Foundation\Http\Middleware\ConvertEmptyStringsToNull;
use Illuminate\Foundation\Http\Middleware\TrimStrings;
use Illuminate\Http\Request;
use Illuminate\Validation\ValidationException;
use Symfony\Component\HttpKernel\Exception\HttpExceptionInterface;

return Application::configure(basePath: dirname(__DIR__))
    ->withRouting(
        api: __DIR__.'/../routes/api.php',
        commands: __DIR__.'/../routes/console.php',
        apiPrefix: '',
    )
    ->withMiddleware(function (Middleware $middleware): void {
        // The requests are JSON whose text is stored as it was sent: a note may be empty or end in a space.
        $middleware->remove([TrimStrings::class, ConvertEmptyStringsToNull::class]);
    })
    ->withExceptions(function (Exceptions $exceptions): void {
        // Errors are JSON with an `error` field; a page request that fails gets Laravel's error page.
        $exceptions->render(fn (ValidationException $e) => response()->json(
            ['error' => 'invalid', 'message' => $e->getMessage(), 'errors' => $e->errors()], 422,
        ));
        $exceptions->render(function (HttpExceptionInterface $e, Request $request) {
            if ($request->expectsJson()) {
                $error = [401 => 'unauthorized', 404 => 'not_found'][$e->getStatusCode()] ?? 'error';

                return response()->json(['error' => $error], $e->getStatusCode());
            }
        });
    })->create();
