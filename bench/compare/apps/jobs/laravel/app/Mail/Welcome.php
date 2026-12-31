<?php

namespace App\Mail;

use App\Models\Account;
use Illuminate\Mail\Mailable;
use Illuminate\Mail\Mailables\Address;
use Illuminate\Mail\Mailables\Content;
use Illuminate\Mail\Mailables\Envelope;
use Illuminate\Mail\Mailables\Headers;

class Welcome extends Mailable
{
    public function __construct(public Account $account) {}

    public function envelope(): Envelope
    {
        return new Envelope(from: new Address('welcome@example.com'), subject: 'Welcome, '.$this->account->name);
    }

    public function content(): Content
    {
        return new Content(text: 'mail.welcome');
    }

    public function headers(): Headers
    {
        return new Headers(text: ['X-Account' => (string) $this->account->id]);
    }
}
