<?php

use Illuminate\Database\Migrations\Migration;
use Illuminate\Database\Schema\Blueprint;
use Illuminate\Support\Facades\Schema;

return new class extends Migration
{
    /**
     * The tables of ../schema.sql, for development and the tests. The measured server opens a database that already has them.
     */
    public function up(): void
    {
        foreach (['invoices', 'contracts', 'customers', 'products', 'orders', 'payments', 'refunds', 'subscriptions', 'plans', 'credits'] as $name) {
            Schema::create($name, function (Blueprint $table) {
                $table->id();
                $table->integer('owner_id');
                $table->integer('amount');
                $table->text('note');
            });
        }

        Schema::create('ledger', function (Blueprint $table) {
            $table->id();
            $table->text('source');
            $table->integer('ref_id');
            $table->integer('amount');
            $table->text('note');
            $table->index(['source', 'ref_id'], 'ledger_ref');
        });
    }
};
