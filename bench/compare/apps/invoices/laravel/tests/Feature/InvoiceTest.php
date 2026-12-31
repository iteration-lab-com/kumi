<?php

namespace Tests\Feature;

use Tests\TestCase;

class InvoiceTest extends TestCase
{
    public function test_ping_answers_without_a_caller(): void
    {
        $this->getJson('/ping')->assertOk()->assertExactJson(['ok' => true]);
    }

    public function test_the_invoice_as_json_has_the_invoice_the_customer_and_the_lines_with_computed_amounts(): void
    {
        $response = $this->getJson('/invoices/1', $this->as(1))->assertOk();

        $this->assertSame(
            '{"invoice":{"id":1,"status":"sent","total":153450,"created_ms":1790000001000,"customer_name":"Acme <Ltd> & Sons","customer_email":"billing@acme.example"},'
            .'"lines":[{"id":1,"description":"Consulting","quantity":3,"unit_price":50000,"amount":150000},{"id":2,"description":"Hosting","quantity":1,"unit_price":3450,"amount":3450}]}',
            $response->getContent(),
        );
    }

    public function test_another_users_invoice_is_not_found(): void
    {
        $this->getJson('/invoices/2', $this->as(1))->assertNotFound()->assertExactJson(['error' => 'not_found']);
        $this->get('/invoices/2', $this->as(1) + ['Accept' => 'text/html'])->assertNotFound();
    }

    public function test_a_signed_out_caller_gets_401(): void
    {
        $this->getJson('/invoices/1')->assertUnauthorized()->assertExactJson(['error' => 'unauthorized']);
        $this->getJson('/invoices')->assertUnauthorized();
        $this->postJson('/invoices/1/lines', ['description' => 'Test', 'quantity' => 1, 'unit_price' => 100])->assertUnauthorized();
        $this->get('/invoices/1', ['Accept' => 'text/html'])->assertUnauthorized();
    }

    public function test_the_invoice_page_has_the_customer_name_escaped_and_the_total_as_money(): void
    {
        $this->get('/invoices/1', $this->as(1) + ['Accept' => 'text/html'])
            ->assertOk()
            ->assertHeader('Content-Type', 'text/html; charset=utf-8')
            ->assertSee('Acme &lt;Ltd&gt; &amp; Sons', escape: false)
            ->assertDontSee('<Ltd>', escape: false)
            ->assertSee('1,534.50')
            ->assertSee('500.00')
            ->assertSee('34.50');
    }

    public function test_the_list_returns_only_the_callers_invoices_newest_first(): void
    {
        $response = $this->getJson('/invoices', $this->as(1))->assertOk();

        $this->assertSame(
            '{"invoices":[{"id":3,"status":"paid","total":0,"created_ms":1790000003000,"customer_name":"Acme <Ltd> & Sons"},'
            .'{"id":1,"status":"sent","total":153450,"created_ms":1790000001000,"customer_name":"Acme <Ltd> & Sons"}]}',
            $response->getContent(),
        );
    }

    public function test_the_list_respects_limit_and_rejects_limits_out_of_range(): void
    {
        $this->getJson('/invoices?limit=1', $this->as(1))->assertOk()->assertJsonCount(1, 'invoices')->assertJsonPath('invoices.0.id', 3);
        $this->getJson('/invoices?limit=0', $this->as(1))->assertUnprocessable()->assertJsonPath('error', 'invalid');
        $this->getJson('/invoices?limit=1000', $this->as(1))->assertUnprocessable()->assertJsonPath('error', 'invalid');
    }
}
