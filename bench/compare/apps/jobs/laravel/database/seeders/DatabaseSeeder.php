<?php

namespace Database\Seeders;

use Illuminate\Database\Seeder;
use Illuminate\Support\Facades\DB;

class DatabaseSeeder extends Seeder
{
    /**
     * The rows the tests start from. Ada has three orders; Grace and Hedy were last seen before the
     * sweep's cut-off (1787408000000), and Hedy is already dormant.
     */
    public function run(): void
    {
        $account = ['created_ms' => 1780000000000, 'welcomed' => 1, 'dormant' => 0];

        DB::table('accounts')->insert([
            ['id' => 1, 'email' => 'ada@example.com', 'name' => 'Ada', 'last_seen_ms' => 1790000000000] + $account,
            ['id' => 2, 'email' => 'grace@example.com', 'name' => 'Grace', 'last_seen_ms' => 1787407999999] + $account,
            ['id' => 3, 'email' => 'hedy@example.com', 'name' => 'Hedy', 'last_seen_ms' => 1780000000000] + ['dormant' => 1] + $account,
            ['id' => 4, 'email' => 'joan@example.com', 'name' => 'Joan', 'last_seen_ms' => 1787408000000] + $account,
        ]);
        DB::table('orders')->insert([
            ['account_id' => 1, 'amount' => 5000],
            ['account_id' => 1, 'amount' => 10000],
            ['account_id' => 1, 'amount' => 250],
            ['account_id' => 2, 'amount' => 700],
        ]);
    }
}
