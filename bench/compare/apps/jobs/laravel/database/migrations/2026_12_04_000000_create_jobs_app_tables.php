<?php

use Illuminate\Database\Migrations\Migration;
use Illuminate\Database\Schema\Blueprint;
use Illuminate\Support\Facades\Schema;

return new class extends Migration
{
    /**
     * The tables of ../schema.sql, for development and the tests. The measured database already has
     * them (the harness makes them from that file before seed.sh runs the migrations for the queue).
     */
    public function up(): void
    {
        if (Schema::hasTable('accounts')) {
            return;
        }

        Schema::create('accounts', function (Blueprint $table) {
            $table->id();
            $table->text('email')->unique();
            $table->text('name');
            $table->integer('created_ms');
            $table->integer('last_seen_ms');
            $table->integer('welcomed');
            $table->integer('dormant');
            $table->index(['dormant', 'last_seen_ms'], 'accounts_seen');
        });

        Schema::create('orders', function (Blueprint $table) {
            $table->id();
            $table->foreignId('account_id')->constrained();
            $table->integer('amount');
            $table->index(['account_id', 'id'], 'orders_account');
        });

        Schema::create('reports', function (Blueprint $table) {
            $table->id();
            $table->foreignId('account_id')->constrained();
            $table->text('status');
            $table->integer('queued_ms');
            $table->integer('done_ms')->nullable();
            $table->integer('orders')->nullable();
            $table->integer('total')->nullable();
            $table->integer('runs');
            $table->index(['account_id', 'id'], 'reports_account');
        });

        Schema::create('sweeps', function (Blueprint $table) {
            $table->id();
            $table->integer('ran_ms');
            $table->integer('marked');
        });
    }
};
