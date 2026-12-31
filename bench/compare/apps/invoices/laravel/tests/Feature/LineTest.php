<?php

namespace Tests\Feature;

use App\Models\Invoice;
use App\Models\Line;
use Illuminate\Support\Facades\DB;
use Tests\TestCase;

class LineTest extends TestCase
{
    public function test_adding_a_line_returns_the_new_line_id_and_updates_the_stored_total(): void
    {
        $response = $this->postJson('/invoices/1/lines', ['description' => '  Test  ', 'quantity' => 3, 'unit_price' => 12050], $this->as(1))->assertOk();

        $line = Line::latest('id')->first();
        $this->assertSame('{"id":1,"line_id":'.$line->id.',"total":189600}', $response->getContent());
        $this->assertSame(189600, Invoice::find(1)->total);
        $this->assertSame('Test', $line->description);
    }

    public function test_adding_a_line_to_another_users_invoice_is_not_found_and_changes_nothing(): void
    {
        $this->postJson('/invoices/2/lines', ['description' => 'Test', 'quantity' => 1, 'unit_price' => 100], $this->as(1))
            ->assertNotFound()
            ->assertExactJson(['error' => 'not_found']);

        $this->assertSame(3, Line::count());
        $this->assertSame(500, Invoice::find(2)->total);
    }

    public function test_a_blank_description_a_zero_quantity_and_a_negative_price_are_each_rejected(): void
    {
        $bodies = [
            ['description' => '   ', 'quantity' => 1, 'unit_price' => 100],
            ['description' => 'Test', 'quantity' => 0, 'unit_price' => 100],
            ['description' => 'Test', 'quantity' => 1, 'unit_price' => -1],
        ];

        foreach ($bodies as $body) {
            $this->postJson('/invoices/1/lines', $body, $this->as(1))->assertUnprocessable()->assertJsonPath('error', 'invalid');
            $this->assertSame(3, Line::count());
        }
    }

    public function test_a_failure_after_the_insert_leaves_no_line_and_the_old_total(): void
    {
        DB::statement("CREATE TRIGGER total_fails BEFORE UPDATE ON invoices BEGIN SELECT RAISE(ABORT, 'forced by the test'); END");

        $this->postJson('/invoices/1/lines', ['description' => 'Test', 'quantity' => 1, 'unit_price' => 100], $this->as(1))->assertServerError();

        $this->assertSame(3, Line::count());
        $this->assertSame(153450, Invoice::find(1)->total);
    }
}
