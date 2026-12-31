<?php

namespace Tests\Feature\G01;

use App\Models\Payment;
use Tests\TestCase;

class S005Test extends TestCase
{
    public function test_adds_and_posts(): void
    {
        $response = $this->postJson('/g01/s005/1', ['amount' => 50, 'note' => 'a'], $this->as(7))->assertOk();

        $this->assertSame('{"id":1,"total":150,"entries":1}', $response->getContent());
        $this->assertSame(150, Payment::find(1)->amount);
    }

    public function test_hides_other_owners(): void
    {
        $this->postJson('/g01/s005/2', ['amount' => 50, 'note' => 'a'], $this->as(7))->assertNotFound()->assertJsonPath('error', 'not_found');
    }

    public function test_rejects_a_zero_change(): void
    {
        $this->postJson('/g01/s005/1', ['amount' => 0, 'note' => 'a'], $this->as(7))->assertUnprocessable()->assertJsonPath('error', 'zero_amount');
    }
}
