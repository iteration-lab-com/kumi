<?php

namespace Tests\Feature\G00;

use App\Models\Customer;
use Tests\TestCase;

class S002Test extends TestCase
{
    public function test_adds_and_posts(): void
    {
        $response = $this->postJson('/g00/s002/1', ['amount' => 50, 'note' => 'a'], $this->as(7))->assertOk();

        $this->assertSame('{"id":1,"total":150,"entries":1}', $response->getContent());
        $this->assertSame(150, Customer::find(1)->amount);
    }

    public function test_hides_other_owners(): void
    {
        $this->postJson('/g00/s002/2', ['amount' => 50, 'note' => 'a'], $this->as(7))->assertNotFound()->assertJsonPath('error', 'not_found');
    }

    public function test_rejects_a_zero_change(): void
    {
        $this->postJson('/g00/s002/1', ['amount' => 0, 'note' => 'a'], $this->as(7))->assertUnprocessable()->assertJsonPath('error', 'zero_amount');
    }
}
