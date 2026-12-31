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
            $table->text('name');
        });

        Schema::create('boards', function (Blueprint $table) {
            $table->id();
            $table->text('name');
            $table->integer('version');
        });

        Schema::create('tasks', function (Blueprint $table) {
            $table->id();
            $table->foreignId('board_id')->constrained();
            $table->foreignId('assignee_id')->constrained('users');
            $table->text('status');
            $table->text('title');
            $table->index(['board_id', 'id'], 'tasks_board');
        });
    }
};
