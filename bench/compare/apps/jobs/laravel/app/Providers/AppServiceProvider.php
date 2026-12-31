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
        // The path of the database and the address of the mail server are given when the server
        // starts (`DB`, `SMTP_HOST`, `SMTP_PORT`), after the configuration was cached by the build,
        // so they are set here and not in config/.
        if ($database = $_SERVER['DB'] ?? null) {
            config(['database.connections.sqlite.database' => $database]);
        }

        if ($host = $_SERVER['SMTP_HOST'] ?? null) {
            config(['mail.mailers.smtp.host' => $host, 'mail.mailers.smtp.port' => (int) ($_SERVER['SMTP_PORT'] ?? 25)]);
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
