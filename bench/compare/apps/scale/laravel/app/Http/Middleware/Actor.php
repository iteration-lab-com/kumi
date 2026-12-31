<?php

namespace App\Http\Middleware;

use Closure;
use Illuminate\Http\Request;
use Symfony\Component\HttpFoundation\Response;

/**
 * The signed-in user, read from `x-kumi-actor: <user id>:user`.
 */
class Actor
{
    public function handle(Request $request, Closure $next): Response
    {
        if (! preg_match('/^(\d+):/', (string) $request->header('x-kumi-actor'), $found)) {
            abort(401);
        }

        $request->attributes->set('actor', (int) $found[1]);

        return $next($request);
    }
}
