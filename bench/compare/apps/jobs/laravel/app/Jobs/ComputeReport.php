<?php

namespace App\Jobs;

use App\Models\Order;
use App\Models\Report;
use Illuminate\Contracts\Queue\ShouldQueue;
use Illuminate\Foundation\Queue\Queueable;
use Illuminate\Support\Facades\DB;

class ComputeReport implements ShouldQueue
{
    use Queueable;

    public function __construct(public Report $report) {}

    /**
     * Count the account's orders and add up their amounts, and store both with the report, in one transaction.
     */
    public function handle(): void
    {
        DB::transaction(function () {
            $sums = Order::where('account_id', $this->report->account_id)
                ->selectRaw('count(*) as orders, coalesce(sum(amount), 0) as total')
                ->toBase()
                ->first();

            $this->report->update([
                'orders' => $sums->orders,
                'total' => $sums->total,
                'status' => 'done',
                'done_ms' => now()->getTimestampMs(),
                'runs' => DB::raw('runs + 1'),
            ]);
        });
    }
}
