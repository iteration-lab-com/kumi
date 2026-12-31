<?php

namespace Database\Seeders;

use Illuminate\Database\Seeder;
use Illuminate\Support\Facades\DB;

class DatabaseSeeder extends Seeder
{
    /**
     * The rows the tests start from: two users, one invoice with two lines for the first, one invoice for the second.
     */
    public function run(): void
    {
        DB::table('users')->insert([
            ['id' => 1, 'email' => 'ada@example.com', 'name' => 'Ada'],
            ['id' => 2, 'email' => 'grace@example.com', 'name' => 'Grace'],
        ]);
        DB::table('customers')->insert([
            ['id' => 1, 'owner_id' => 1, 'name' => 'Acme <Ltd> & Sons', 'email' => 'billing@acme.example'],
            ['id' => 2, 'owner_id' => 2, 'name' => 'Globex', 'email' => 'pay@globex.example'],
        ]);
        DB::table('invoices')->insert([
            ['id' => 1, 'owner_id' => 1, 'customer_id' => 1, 'status' => 'sent', 'total' => 153450, 'created_ms' => 1790000001000],
            ['id' => 2, 'owner_id' => 2, 'customer_id' => 2, 'status' => 'draft', 'total' => 500, 'created_ms' => 1790000002000],
            ['id' => 3, 'owner_id' => 1, 'customer_id' => 1, 'status' => 'paid', 'total' => 0, 'created_ms' => 1790000003000],
        ]);
        DB::table('lines')->insert([
            ['id' => 1, 'invoice_id' => 1, 'description' => 'Consulting', 'quantity' => 3, 'unit_price' => 50000],
            ['id' => 2, 'invoice_id' => 1, 'description' => 'Hosting', 'quantity' => 1, 'unit_price' => 3450],
            ['id' => 3, 'invoice_id' => 2, 'description' => 'Stickers', 'quantity' => 5, 'unit_price' => 100],
        ]);
    }
}
