<?php

namespace App\Http\Controllers\G00;

use App\Http\Controllers\Controller;
use App\Models\Invoice;
use App\Models\LedgerEntry;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;
use Illuminate\Support\Facades\DB;

class S000Controller extends Controller
{
    private const MIN_AMOUNT = -1000;

    private const MAX_AMOUNT = 100000; // bench-edit

    private const MAX_NOTE = 200;

    /**
     * POST /g00/s000/{id}: adjust a row in invoices and post the change to the ledger.
     */
    public function __invoke(Request $request, int $id): JsonResponse
    {
        $change = $request->validate([
            'amount' => ['required', 'integer:strict', 'between:'.self::MIN_AMOUNT.','.self::MAX_AMOUNT],
            'note' => ['present', 'string', 'max:'.self::MAX_NOTE],
        ]);

        if ($change['amount'] === 0) {
            return response()->json(['error' => 'zero_amount', 'message' => 'The change must not be zero.'], 422);
        }

        return DB::transaction(function () use ($request, $change, $id) {
            $invoice = Invoice::ownedBy($request->attributes->get('actor'))->findOrFail($id);
            $invoice->update(['amount' => $invoice->amount + $change['amount']]);
            LedgerEntry::create(['source' => 'invoices', 'ref_id' => $invoice->id, 'amount' => $change['amount'], 'note' => $change['note']]);

            return response()->json(['id' => $invoice->id, 'total' => $invoice->amount, 'entries' => LedgerEntry::of($invoice)->count()]);
        });
    }
}
