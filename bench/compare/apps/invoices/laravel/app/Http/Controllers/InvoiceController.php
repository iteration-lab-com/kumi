<?php

namespace App\Http\Controllers;

use App\Models\Invoice;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;
use Illuminate\View\View;

class InvoiceController extends Controller
{
    /**
     * The caller's newest invoices.
     */
    public function index(Request $request): JsonResponse
    {
        $limit = $request->validate(['limit' => ['integer', 'between:1,100']])['limit'] ?? 20;

        return response()->json([
            'invoices' => Invoice::ownedBy($request->attributes->get('actor'))->withCustomer()->latest('invoices.id')->limit($limit)->get(),
        ]);
    }

    /**
     * One invoice with its lines, as JSON or as a page.
     */
    public function show(Request $request, int $id): JsonResponse|View
    {
        $invoice = Invoice::ownedBy($request->attributes->get('actor'))
            ->withCustomer()
            ->addSelect('customers.email as customer_email')
            ->findOrFail($id);
        $lines = $invoice->lines()->withAmount()->oldest('id')->get();

        if ($request->expectsJson()) {
            return response()->json(['invoice' => $invoice, 'lines' => $lines]);
        }

        return view('invoices.show', ['invoice' => $invoice, 'lines' => $lines]);
    }
}
