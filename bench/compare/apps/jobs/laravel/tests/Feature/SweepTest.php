<?php

namespace Tests\Feature;

use App\Models\Account;
use App\Models\Sweep;
use App\Tasks\SweepDormantAccounts;
use Tests\TestCase;

class SweepTest extends TestCase
{
    public function test_the_sweep_marks_exactly_the_accounts_last_seen_before_the_cut_off_and_records_one_row_with_their_number(): void
    {
        $before = now()->getTimestampMs();

        (new SweepDormantAccounts)();

        // Grace was last seen a millisecond before the cut-off, Joan at the cut-off; Hedy was dormant already.
        $this->assertSame([2, 3], Account::where('dormant', 1)->orderBy('id')->pluck('id')->all());
        $sweep = Sweep::sole();
        $this->assertSame(1, $sweep->marked);
        $this->assertTrue($before <= $sweep->ran_ms && $sweep->ran_ms <= now()->getTimestampMs());
    }

    public function test_a_second_sweep_marks_none_and_records_a_row_with_0(): void
    {
        (new SweepDormantAccounts)();
        (new SweepDormantAccounts)();

        $this->assertSame([1, 0], Sweep::orderBy('id')->pluck('marked')->all());
        $this->assertSame(2, Account::where('dormant', 1)->count());
    }
}
