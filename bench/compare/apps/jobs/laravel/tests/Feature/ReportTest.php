<?php

namespace Tests\Feature;

use App\Jobs\ComputeReport;
use App\Models\Account;
use App\Models\Report;
use Illuminate\Queue\Events\JobQueued;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Event;
use Illuminate\Support\Facades\Queue;
use RuntimeException;
use Tests\TestCase;

class ReportTest extends TestCase
{
    private function report(int $account = 1): Report
    {
        return Report::create(['account_id' => $account, 'status' => 'queued', 'queued_ms' => now()->getTimestampMs(), 'runs' => 0]);
    }

    public function test_asking_for_a_report_stores_it_queued_with_no_runs_and_queues_exactly_one_report_job(): void
    {
        Queue::fake();
        $before = now()->getTimestampMs();

        $response = $this->postJson('/accounts/1/reports', [], $this->as(1))->assertOk();

        $report = Report::sole();
        $this->assertSame('{"id":'.$report->id.'}', $response->getContent());
        $this->assertSame([1, 'queued', 0, null, null, null], [$report->account_id, $report->status, $report->runs, $report->done_ms, $report->orders, $report->total]);
        $this->assertTrue($before <= $report->queued_ms && $report->queued_ms <= now()->getTimestampMs());
        Queue::assertPushedTimes(ComputeReport::class, 1);
        Queue::assertPushed(fn (ComputeReport $job) => $job->report->is($report));
    }

    public function test_asking_for_a_report_of_another_account_is_not_found_and_queues_nothing_and_a_signed_out_caller_gets_401(): void
    {
        Queue::fake();

        $this->postJson('/accounts/2/reports', [], $this->as(1))->assertNotFound()->assertExactJson(['error' => 'not_found']);
        $this->postJson('/accounts/999/reports', [], $this->as(999))->assertNotFound();
        $this->postJson('/accounts/1/reports')->assertUnauthorized()->assertExactJson(['error' => 'unauthorized']);

        $this->assertSame(0, Report::count());
        Queue::assertNothingPushed();
    }

    public function test_the_report_job_sets_the_number_of_orders_their_sum_done_and_one_run(): void
    {
        $report = $this->report();
        $before = now()->getTimestampMs();

        ComputeReport::dispatchSync($report);

        $report->refresh();
        $this->assertSame([3, 15250, 'done', 1], [$report->orders, $report->total, $report->status, $report->runs]);
        $this->assertTrue($before <= $report->done_ms && $report->done_ms <= now()->getTimestampMs());
    }

    public function test_the_report_job_run_a_second_time_leaves_the_same_numbers_and_two_runs(): void
    {
        $report = $this->report();

        ComputeReport::dispatchSync($report);
        ComputeReport::dispatchSync($report->fresh());

        $report->refresh();
        $this->assertSame([3, 15250, 'done', 2], [$report->orders, $report->total, $report->status, $report->runs]);
    }

    public function test_a_report_job_that_fails_after_its_update_leaves_the_report_queued_and_is_kept_to_be_run_again(): void
    {
        // On the queue this app runs in production (the database), worked by the real worker.
        config(['queue.default' => 'database']);
        $report = $this->report();
        ComputeReport::dispatch($report);
        DB::statement("CREATE TRIGGER report_fails AFTER UPDATE ON reports BEGIN SELECT RAISE(ABORT, 'forced by the test'); END");

        $this->artisan('queue:work', ['--once' => true]);

        $report->refresh();
        $this->assertSame(['queued', 0, null, null, null], [$report->status, $report->runs, $report->done_ms, $report->orders, $report->total]);
        // With the default of one try, a job that threw is not tried again by itself: it waits in failed_jobs.
        $this->assertSame([0, 1], [DB::table('jobs')->count(), DB::table('failed_jobs')->count()]);

        DB::statement('DROP TRIGGER report_fails');
        $this->artisan('queue:retry', ['id' => ['all']]);
        $this->artisan('queue:work', ['--once' => true]);

        $this->assertSame(['done', 1], [$report->fresh()->status, $report->fresh()->runs]);
    }

    public function test_a_report_is_shown_queued_with_nulls_and_done_with_its_numbers_and_another_accounts_is_not_found(): void
    {
        $report = $this->report();

        $this->assertSame('{"id":'.$report->id.',"status":"queued","orders":null,"total":null}', $this->getJson("/reports/{$report->id}", $this->as(1))->assertOk()->getContent());

        ComputeReport::dispatchSync($report);

        $this->assertSame('{"id":'.$report->id.',"status":"done","orders":3,"total":15250}', $this->getJson("/reports/{$report->id}", $this->as(1))->assertOk()->getContent());
        $this->getJson("/reports/{$report->id}", $this->as(2))->assertNotFound()->assertExactJson(['error' => 'not_found']);
        $this->getJson("/reports/{$report->id}")->assertUnauthorized();
    }

    public function test_a_request_that_fails_after_it_queued_its_job_leaves_neither_the_row_nor_the_job(): void
    {
        // On the database queue: the job is a row written inside the request's transaction.
        config(['queue.default' => 'database']);
        Event::listen(JobQueued::class, fn () => throw new RuntimeException('forced by the test'));

        $this->postJson('/accounts/1/reports', [], $this->as(1))->assertServerError();
        $this->postJson('/signups', ['email' => 'lin@example.com', 'name' => 'Lin'])->assertServerError();

        $this->assertSame([0, 4, 0], [Report::count(), Account::count(), DB::table('jobs')->count()]);

        // Without the failure the same two requests leave their rows and one job each.
        Event::forget(JobQueued::class);
        $this->postJson('/accounts/1/reports', [], $this->as(1))->assertOk();
        $this->postJson('/signups', ['email' => 'lin@example.com', 'name' => 'Lin'])->assertOk();

        $this->assertSame([1, 5, 2], [Report::count(), Account::count(), DB::table('jobs')->count()]);
    }
}
