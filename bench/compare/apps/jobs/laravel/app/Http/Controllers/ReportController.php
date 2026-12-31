<?php

namespace App\Http\Controllers;

use App\Jobs\ComputeReport;
use App\Models\Account;
use App\Models\Report;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;
use Illuminate\Support\Facades\DB;

class ReportController extends Controller
{
    /**
     * Store a report for the caller's account and queue the job that computes it, in one transaction.
     */
    public function store(Request $request, int $id): JsonResponse
    {
        abort_unless($id === $request->attributes->get('actor'), 404);

        $report = DB::transaction(function () use ($id) {
            $report = Account::findOrFail($id)->reports()->create(['status' => 'queued', 'queued_ms' => now()->getTimestampMs(), 'runs' => 0]);

            ComputeReport::dispatch($report);

            return $report;
        });

        return response()->json(['id' => $report->id]);
    }

    /**
     * A report of the caller's account.
     */
    public function show(Request $request, int $id): JsonResponse
    {
        $report = Report::where('account_id', $request->attributes->get('actor'))->findOrFail($id);

        return response()->json($report->only('id', 'status', 'orders', 'total'));
    }
}
