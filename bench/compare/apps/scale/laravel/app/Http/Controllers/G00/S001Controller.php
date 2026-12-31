<?php

namespace App\Http\Controllers\G00;

use App\Http\Controllers\Controller;
use App\Models\Contract;
use App\Models\LedgerEntry;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;
use Illuminate\Support\Facades\DB;

class S001Controller extends Controller
{
    private const MIN_AMOUNT = -1001;

    private const MAX_AMOUNT = 100001;

    private const MAX_NOTE = 200;

    /**
     * POST /g00/s001/{id}: adjust a row in contracts and post the change to the ledger.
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
            $contract = Contract::ownedBy($request->attributes->get('actor'))->findOrFail($id);
            $contract->update(['amount' => $contract->amount + $change['amount']]);
            LedgerEntry::create(['source' => 'contracts', 'ref_id' => $contract->id, 'amount' => $change['amount'], 'note' => $change['note']]);

            return response()->json(['id' => $contract->id, 'total' => $contract->amount, 'entries' => LedgerEntry::of($contract)->count()]);
        });
    }
}
