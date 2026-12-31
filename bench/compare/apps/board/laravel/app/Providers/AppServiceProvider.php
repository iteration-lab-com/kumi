<?php

namespace App\Providers;

use Illuminate\Support\Facades\Blade;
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
        if ($database = $_SERVER['DB'] ?? null) {
            config(['database.connections.sqlite.database' => $database]);
        }
    }

    /**
     * Bootstrap any application services.
     */
    public function boot(): void
    {
        // Integer cents as `1,234.50`.
        Blade::directive('money', fn (string $cents) => "<?php echo number_format(($cents) / 100, 2); ?>");
    }
}
