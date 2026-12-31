<?php

namespace App\Jobs;

use App\Mail\Welcome;
use App\Models\Account;
use Illuminate\Contracts\Queue\ShouldQueue;
use Illuminate\Foundation\Queue\Queueable;
use Illuminate\Support\Facades\Mail;

class WelcomeAccount implements ShouldQueue
{
    use Queueable;

    public function __construct(public Account $account) {}

    /**
     * Send the welcome mail, then mark the account as welcomed.
     */
    public function handle(): void
    {
        Mail::to($this->account->email)->send(new Welcome($this->account));

        $this->account->update(['welcomed' => 1]);
    }
}
