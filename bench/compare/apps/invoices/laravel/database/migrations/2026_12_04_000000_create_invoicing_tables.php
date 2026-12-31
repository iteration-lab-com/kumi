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
        Schema::create('users', function (Blueprint $table) {
            $table->id();
            $table->text('email')->unique();
            $table->text('name');
        });

        Schema::create('customers', function (Blueprint $table) {
            $table->id();
            $table->foreignId('owner_id')->constrained('users');
            $table->text('name');
            $table->text('email');
            $table->index(['owner_id', 'id'], 'customers_owner');
        });

        Schema::create('invoices', function (Blueprint $table) {
            $table->id();
            $table->foreignId('owner_id')->constrained('users');
            $table->foreignId('customer_id')->constrained();
            $table->text('status');
            $table->integer('total');
            $table->integer('created_ms');
            $table->index(['owner_id', 'id'], 'invoices_owner');
        });

        Schema::create('lines', function (Blueprint $table) {
            $table->id();
            $table->foreignId('invoice_id')->constrained();
            $table->text('description');
            $table->integer('quantity');
            $table->integer('unit_price');
            $table->index('invoice_id', 'lines_invoice');
        });
    }
};
