<?php

namespace Tests\Feature;

use App\Jobs\WelcomeAccount;
use App\Models\Account;
use Illuminate\Support\Facades\Mail;
use Illuminate\Support\Facades\Queue;
use Tests\TestCase;

class SignupTest extends TestCase
{
    public function test_ping_answers_without_a_caller(): void
    {
        $this->getJson('/ping')->assertOk()->assertExactJson(['ok' => true]);
    }

    public function test_a_sign_up_stores_the_account_trimmed_and_in_lower_case_and_queues_one_welcome_job_without_running_it(): void
    {
        Queue::fake();
        $before = now()->getTimestampMs();

        $response = $this->postJson('/signups', ['email' => '  Lin.Lee@Example.COM ', 'name' => '  Lin Lee  '])->assertOk();

        $account = Account::latest('id')->first();
        $this->assertSame('{"id":'.$account->id.'}', $response->getContent());
        $this->assertSame(['lin.lee@example.com', 'Lin Lee', 0, 0], [$account->email, $account->name, $account->welcomed, $account->dormant]);
        $this->assertTrue($before <= $account->created_ms && $account->created_ms <= now()->getTimestampMs() && $account->last_seen_ms === $account->created_ms);
        Queue::assertPushedTimes(WelcomeAccount::class, 1);
        Queue::assertPushed(fn (WelcomeAccount $job) => $job->account->is($account));
    }

    public function test_a_sign_up_with_an_email_that_is_taken_is_409_stores_nothing_and_queues_nothing(): void
    {
        Queue::fake();

        $this->postJson('/signups', ['email' => ' ADA@example.com', 'name' => 'Another Ada'])->assertConflict()->assertExactJson(['error' => 'taken']);

        $this->assertSame(4, Account::count());
        Queue::assertNothingPushed();
    }

    public function test_a_missing_name_an_email_without_an_at_sign_and_a_name_of_101_characters_are_each_rejected_and_nothing_is_queued(): void
    {
        Queue::fake();

        foreach ([['email' => 'lin@example.com'], ['email' => 'lin.example.com', 'name' => 'Lin'], ['email' => 'lin@example.com', 'name' => str_repeat('x', 101)]] as $body) {
            $this->postJson('/signups', $body)->assertUnprocessable()->assertJsonPath('error', 'invalid');
        }

        $this->assertSame(4, Account::count());
        Queue::assertNothingPushed();
    }

    public function test_the_welcome_job_sends_one_mail_with_exactly_the_sender_recipient_subject_header_and_text_and_sets_welcomed(): void
    {
        $account = Account::create(['email' => 'lin@example.com', 'name' => 'Lin & Lee <3', 'created_ms' => 1, 'last_seen_ms' => 1, 'welcomed' => 0, 'dormant' => 0]);

        WelcomeAccount::dispatchSync($account);

        // The tests' mailer keeps what it was given: the message as it would go to the mail server.
        $messages = Mail::mailer()->getSymfonyTransport()->messages();
        $this->assertCount(1, $messages);
        $mail = $messages[0]->getOriginalMessage();
        $this->assertSame(['welcome@example.com'], array_map(fn ($address) => $address->getAddress(), $mail->getFrom()));
        $this->assertSame(['lin@example.com'], array_map(fn ($address) => $address->getAddress(), $mail->getTo()));
        $this->assertSame('Welcome, Lin & Lee <3', $mail->getSubject());
        $this->assertSame((string) $account->id, $mail->getHeaders()->get('X-Account')->getBodyAsString());
        $this->assertSame("Hello Lin & Lee <3, your account {$account->id} is ready.", rtrim($mail->getTextBody(), "\n"));
        $this->assertNull($mail->getHtmlBody());
        $this->assertSame(1, $account->fresh()->welcomed);
    }
}
