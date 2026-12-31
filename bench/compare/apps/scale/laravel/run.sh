#!/bin/sh
# FrankenPHP's `php-server` over public/, the command of Laravel's deployment guide: classic
# mode, where every request starts the framework anew, as under PHP-FPM. It starts two PHP
# threads per processor. APP_ENV, APP_DEBUG and the rest come from the configuration the build
# cached; DB is read when the app starts (app/Providers/AppServiceProvider.php).
set -eu
cd "$(dirname "$0")"
exec "${FRANKENPHP:-${KUMI_BENCH_TOOLS:-$HOME/.cache/kumi-bench-tools}/frankenphp-1.14.1/frankenphp}" php-server --root public/ --listen "127.0.0.1:${PORT}"
