<?php

namespace Database\Seeders;

use Illuminate\Database\Seeder;
use Illuminate\Support\Facades\DB;

class DatabaseSeeder extends Seeder
{
    /**
     * The rows the tests start from: two users, two boards, three tasks on the first board (one
     * with a title that must be escaped) and one on the second.
     */
    public function run(): void
    {
        DB::table('users')->insert([['id' => 1, 'name' => 'Ada'], ['id' => 2, 'name' => 'Grace']]);
        DB::table('boards')->insert([['id' => 1, 'name' => 'Launch', 'version' => 0], ['id' => 2, 'name' => 'Backlog', 'version' => 0]]);
        DB::table('tasks')->insert([
            ['id' => 1, 'board_id' => 1, 'assignee_id' => 1, 'status' => 'todo', 'title' => 'Write the plan'],
            ['id' => 2, 'board_id' => 1, 'assignee_id' => 2, 'status' => 'doing', 'title' => 'Fix <b>bold</b> & "quotes"'],
            ['id' => 3, 'board_id' => 1, 'assignee_id' => 1, 'status' => 'done', 'title' => 'Book a room'],
            ['id' => 4, 'board_id' => 2, 'assignee_id' => 2, 'status' => 'todo', 'title' => 'Tidy up'],
        ]);
    }
}
