<?php

namespace Tests\Feature;

use Tests\TestCase;

class BoardTest extends TestCase
{
    public function test_ping_answers_without_a_caller(): void
    {
        $this->getJson('/ping')->assertOk()->assertExactJson(['ok' => true]);
    }

    public function test_the_board_as_json_has_the_board_with_its_version_and_its_tasks_in_order_of_id_with_the_assignees_name(): void
    {
        $response = $this->getJson('/boards/1', $this->as(1))->assertOk();

        $this->assertSame(
            '{"board":{"id":1,"name":"Launch","version":0},"tasks":['
            .'{"id":1,"status":"todo","title":"Write the plan","assignee_name":"Ada"},'
            .'{"id":2,"status":"doing","title":"Fix <b>bold</b> & \"quotes\"","assignee_name":"Grace"},'
            .'{"id":3,"status":"done","title":"Book a room","assignee_name":"Ada"}]}',
            $response->getContent(),
        );
    }

    public function test_a_signed_out_caller_gets_401_for_the_page_the_json_and_the_change(): void
    {
        $this->get('/boards/1', ['Accept' => 'text/html'])->assertUnauthorized();
        $this->getJson('/boards/1')->assertUnauthorized()->assertExactJson(['error' => 'unauthorized']);
        $this->postJson('/boards/1/tasks/1', ['status' => 'done'])->assertUnauthorized();
    }

    public function test_a_board_that_does_not_exist_is_not_found(): void
    {
        $this->getJson('/boards/9', $this->as(1))->assertNotFound()->assertExactJson(['error' => 'not_found']);
        $this->get('/boards/9', $this->as(1) + ['Accept' => 'text/html'])->assertNotFound();
        $this->postJson('/boards/9/tasks/1', ['status' => 'done'], $this->as(1))->assertNotFound();
    }

    public function test_the_page_has_a_tasks_title_escaped_and_the_three_column_headings(): void
    {
        $this->get('/boards/1', $this->as(1) + ['Accept' => 'text/html'])
            ->assertOk()
            ->assertSee('<h1>Launch</h1>', false)
            ->assertSeeInOrder(['<h2>todo</h2>', 'Write the plan', '<h2>doing</h2>', 'Fix &lt;b&gt;bold&lt;/b&gt; &amp; &quot;quotes&quot;', 'Grace', '<h2>done</h2>', 'Book a room'], false)
            ->assertDontSee('<b>bold</b>', false)
            ->assertDontSee('Tidy up');
    }
}
