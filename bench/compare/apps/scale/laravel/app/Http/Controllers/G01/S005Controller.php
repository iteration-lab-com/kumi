<?php

namespace App\Http\Controllers\G01;

use App\Http\Controllers\Controller;
use App\Models\LedgerEntry;
use App\Models\Payment;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;
use Illuminate\Support\Facades\DB;

class S005Controller extends Controller
{
    private const MIN_AMOUNT = -1005;

    private const MAX_AMOUNT = 100005;

    private const MAX_NOTE = 200;

    /**
     * POST /g01/s005/{id}: adjust a row in payments and post the change to the ledger.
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
            $payment = Payment::ownedBy($request->attributes->get('actor'))->findOrFail($id);
            $payment->update(['amount' => $payment->amount + $change['amount']]);
            LedgerEntry::create(['source' => 'payments', 'ref_id' => $payment->id, 'amount' => $change['amount'], 'note' => $change['note']]);

            return response()->json(['id' => $payment->id, 'total' => $payment->amount, 'entries' => LedgerEntry::of($payment)->count()]);
        });
    }
}
