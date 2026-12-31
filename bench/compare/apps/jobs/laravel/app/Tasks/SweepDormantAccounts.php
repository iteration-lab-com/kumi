<?php

namespace App\Tasks;

use App\Models\Account;
use App\Models\Sweep;
use Illuminate\Support\Facades\DB;

class SweepDormantAccounts
{
    /**
     * Accounts last seen before this moment are dormant: 30 days before the seed's T0, in Unix milliseconds.
     */
    private const CUTOFF_MS = 1787408000000;

    /**
     * Mark the dormant accounts and record the sweep, in one transaction.
     */
    public function __invoke(): void
    {
        DB::transaction(function () {
            $marked = Account::where('dormant', 0)->where('last_seen_ms', '<', self::CUTOFF_MS)->update(['dormant' => 1]);

            Sweep::create(['ran_ms' => now()->getTimestampMs(), 'marked' => $marked]);
        });
    }
}
