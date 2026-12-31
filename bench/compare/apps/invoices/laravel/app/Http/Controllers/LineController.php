<?php

namespace App\Http\Controllers;

use App\Http\Requests\StoreLineRequest;
use App\Models\Invoice;
use Illuminate\Http\JsonResponse;
use Illuminate\Support\Facades\DB;

class LineController extends Controller
{
    /**
     * Add a line to an invoice and set the invoice's total to the sum of its lines, in one transaction.
     */
    public function store(StoreLineRequest $request, int $id): JsonResponse
    {
        return DB::transaction(function () use ($request, $id) {
            $invoice = Invoice::ownedBy($request->attributes->get('actor'))->findOrFail($id);
            $line = $invoice->lines()->create($request->validated());
            $invoice->update(['total' => $invoice->lines()->sum(DB::raw('quantity * unit_price'))]);

            return response()->json(['id' => $invoice->id, 'line_id' => $line->id, 'total' => $invoice->total]);
        });
    }
}
