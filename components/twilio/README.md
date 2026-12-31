# twilio

Outbound SMS delivery through Twilio with status persistence and a verified status callback endpoint. The files are yours now: this folder (`components/twilio/`) is only the copy they were made from.

## What was added

- Table `twilio_messages`: stores every sent SMS with its Twilio `sid`, sender/recipient numbers, body, current `status`, and any `error_code`.
- Job `twilio/send`: posts an SMS to `https://api.twilio.com/2010-04-01/Accounts/<sid>/Messages.json` using HTTP Basic auth (`TWILIO_AUTH`) and records the message SID and initial status.
- `POST /webhooks/twilio/status` (`twilio/status`): updates `twilio_messages.status` and `error_code` as Twilio reports delivery transitions (`queued`, `sent`, `delivered`, `failed`, `undelivered`).

## After adding

1. Set the `TWILIO_AUTH` secret (HTTP Basic auth value) and configure your Twilio Messaging callback URL to `/webhooks/twilio/status`.
2. Add `"twilio/send"` to `[effects] jobs` in any script that sends SMS and queue it:

```rust
cx.jobs.twilio_send(0, "+4512345678".into(), "Your verification code is 482910.".into(), None, None);
```

## What is safe to change

- Retry policy, sender defaults, and extra metadata columns stored on `twilio_messages` (via a migration).
- Status-handling rules inside `scripts/twilio/status/body.rs` (for example triggering alerts or fallback mail on `failed`/`undelivered`).

Keep: signature verification on `twilio/status` and persisting the Twilio message SID before returning from `twilio/send`.
