<?php

namespace Tests\Feature;

use Tests\TestCase;

class AppTest extends TestCase
{
    public function test_ping_answers_without_a_caller(): void
    {
        $this->getJson('/ping')->assertOk()->assertExactJson(['ok' => true]);
    }

    public function test_a_signed_out_caller_gets_401(): void
    {
        $this->postJson('/g00/s000/1', ['amount' => 50, 'note' => 'a'])->assertUnauthorized()->assertExactJson(['error' => 'unauthorized']);
    }
}
