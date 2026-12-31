<?php

namespace App\Providers;

use Illuminate\Support\ServiceProvider;

class AppServiceProvider extends ServiceProvider
{
    /**
     * Register any application services.
     */
    public function register(): void
    {
        // The path of the database is given when the server starts (the `DB` variable), after the
        // configuration was cached by the build, so it is set here and not in config/database.php.
        // The sessions are in a database of their own next to it (run.sh puts an empty one there).
        if ($database = $_SERVER['DB'] ?? null) {
            config([
                'database.connections.sqlite.database' => $database,
                'database.connections.sessions.database' => $database.'.sessions.sqlite3',
            ]);
        }
    }

    /**
     * Bootstrap any application services.
     */
    public function boot(): void
    {
        //
    }
}
