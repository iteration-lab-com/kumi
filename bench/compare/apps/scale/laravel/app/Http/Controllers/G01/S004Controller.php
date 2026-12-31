<?php

namespace App\Http\Controllers\G01;

use App\Http\Controllers\Controller;
use App\Models\LedgerEntry;
use App\Models\Order;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;
use Illuminate\Support\Facades\DB;

class S004Controller extends Controller
{
    private const MIN_AMOUNT = -1004;

    private const MAX_AMOUNT = 100004;

    private const MAX_NOTE = 200;

    /**
     * POST /g01/s004/{id}: adjust a row in orders and post the change to the ledger.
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
            $order = Order::ownedBy($request->attributes->get('actor'))->findOrFail($id);
            $order->update(['amount' => $order->amount + $change['amount']]);
            LedgerEntry::create(['source' => 'orders', 'ref_id' => $order->id, 'amount' => $change['amount'], 'note' => $change['note']]);

            return response()->json(['id' => $order->id, 'total' => $order->amount, 'entries' => LedgerEntry::of($order)->count()]);
        });
    }
}
