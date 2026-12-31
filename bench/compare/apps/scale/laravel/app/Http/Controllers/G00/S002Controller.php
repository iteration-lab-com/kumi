<?php

namespace App\Http\Controllers\G00;

use App\Http\Controllers\Controller;
use App\Models\Customer;
use App\Models\LedgerEntry;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;
use Illuminate\Support\Facades\DB;

class S002Controller extends Controller
{
    private const MIN_AMOUNT = -1002;

    private const MAX_AMOUNT = 100002;

    private const MAX_NOTE = 200;

    /**
     * POST /g00/s002/{id}: adjust a row in customers and post the change to the ledger.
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
            $customer = Customer::ownedBy($request->attributes->get('actor'))->findOrFail($id);
            $customer->update(['amount' => $customer->amount + $change['amount']]);
            LedgerEntry::create(['source' => 'customers', 'ref_id' => $customer->id, 'amount' => $change['amount'], 'note' => $change['note']]);

            return response()->json(['id' => $customer->id, 'total' => $customer->amount, 'entries' => LedgerEntry::of($customer)->count()]);
        });
    }
}
