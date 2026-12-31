# expo-push

Batched Expo Push Notifications with receipt verification and stale-token cleanup. The files are yours now: this folder (`components/expo-push/`) is only the copy they were made from.

## What was added

- Tables: `expo_push_tokens` (one row per device token per user) and `expo_push_tickets` (pending/delivered/failed Expo push tickets).
- `POST /push/tokens` (`expo_push/register`): registers or reactivates a signed-in caller's `ExponentPushToken[...]` / `ExpoPushToken[...]` token.
- `POST /push/tokens/unregister` (`expo_push/unregister`): deactivates a token on sign-out.
- Job `expo_push/send`: sends a notification to every active device of `user_id` in batches of up to 100 messages via `https://exp.host/--/api/v2/push/send`, records ticket ids, and immediately deactivates tokens rejected with `DeviceNotRegistered`.
- Scheduled job `expo_push/receipts` (`every 15m`): polls `https://exp.host/--/api/v2/push/getReceipts` for pending tickets, updates delivery status, and deactivates unregistered devices.

## After adding

1. Add `"expo_push/send"` to `[effects] jobs` in any script that sends mobile push notifications and queue it:

```rust
cx.jobs.expo_push_send(0, user_id, "Invoice paid".into(), "Invoice #1042 was paid.".into(), None);
```

2. Call `POST /push/tokens` from your mobile app after sign-in and `POST /push/tokens/unregister` on sign-out.

## What is safe to change

- Batch sizes, retry cadence, and receipt polling frequency (`schedule` in `scripts/expo_push/receipts/spec.toml`).
- Adding optional sound, badge, or category fields to the payload built in `scripts/expo_push/send/body.rs`.

Keep: scoping `expo_push/register` and `expo_push/unregister` to `cx.actor.id`, and deactivating tokens reported as `DeviceNotRegistered`.
