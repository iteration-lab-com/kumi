<?php

namespace Database\Seeders;

use Illuminate\Database\Seeder;
use Illuminate\Support\Facades\DB;

class DatabaseSeeder extends Seeder
{
    /**
     * The rows the tests start from: in each of the ten tables, row 1 of user 7 and row 2 of user 8, each with amount 100.
     */
    public function run(): void
    {
        foreach (['invoices', 'contracts', 'customers', 'products', 'orders', 'payments', 'refunds', 'subscriptions', 'plans', 'credits'] as $table) {
            DB::table($table)->insert([
                ['id' => 1, 'owner_id' => 7, 'amount' => 100, 'note' => 'mine'],
                ['id' => 2, 'owner_id' => 8, 'amount' => 100, 'note' => 'theirs'],
            ]);
        }
    }
}
