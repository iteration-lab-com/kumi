<?php

namespace App\Http\Controllers\G01;

use App\Http\Controllers\Controller;
use App\Models\LedgerEntry;
use App\Models\Product;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;
use Illuminate\Support\Facades\DB;

class S003Controller extends Controller
{
    private const MIN_AMOUNT = -1003;

    private const MAX_AMOUNT = 100003;

    private const MAX_NOTE = 200;

    /**
     * POST /g01/s003/{id}: adjust a row in products and post the change to the ledger.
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
            $product = Product::ownedBy($request->attributes->get('actor'))->findOrFail($id);
            $product->update(['amount' => $product->amount + $change['amount']]);
            LedgerEntry::create(['source' => 'products', 'ref_id' => $product->id, 'amount' => $change['amount'], 'note' => $change['note']]);

            return response()->json(['id' => $product->id, 'total' => $product->amount, 'entries' => LedgerEntry::of($product)->count()]);
        });
    }
}
