# clerk-auth

Clerk authentication and organization sync for a Kumi app: verifies Clerk RS256 session JWTs locally against your Clerk JWKS (zero external network round-trip on sign-in) and syncs users, organizations, and memberships from Clerk webhooks. The files are yours now: this folder (`components/clerk-auth/`) is only the copy they were made from.

## What was added

| Script | Route | What it does |
|---|---|---|
| `clerk/exchange` | `POST /auth/clerk/exchange` | Verifies a Clerk RS256 JWT against `CLERK_JWKS_JSON` and `CLERK_ISSUER`, upserts the user and active organization membership, and signs the caller into a Kumi session. |
| `clerk/webhook` | `POST /webhooks/clerk` | Signed webhook handler that idempotently syncs `user.created`, `user.updated`, `user.deleted`, `organizationMembership.created`, and `organizationMembership.deleted`. |

Tables (at the end of `schema.sql`): `clerk_users`, `clerk_orgs`, `clerk_org_memberships`, and `clerk_webhook_events`.

## After adding

1. **Configure your Clerk instance** via environment variables (no hardcoded keys in `body.rs`):
   - `CLERK_ISSUER`: your Clerk Frontend API URL (e.g. `https://<instance>.clerk.accounts.dev` or your custom auth domain).
   - `CLERK_JWKS_JSON`: the JSON returned by `<CLERK_ISSUER>/.well-known/jwks.json`.
   - `CLERK_AUDIENCE` (optional): expected `aud` claim if your Clerk JWT template sets one.
   - `CLERK_AZP` (optional): comma-separated allowed `azp` origins (e.g. `https://app.example.com`).
2. **Register the webhook in Clerk**:
   - Endpoint URL: `<your address>/webhooks/clerk`
   - Events: `user.created`, `user.updated`, `user.deleted`, `organizationMembership.created`, `organizationMembership.deleted`
   - Set the signing secret as `CLERK_WEBHOOK_SECRET` in the server's environment.
3. **Examples** in `scripts/clerk/exchange/spec.toml` stage test `CLERK_ISSUER` and `CLERK_JWKS_JSON` values under `[examples] env`, so your tests keep passing as you rotate production keys.

## What is safe to change

- Role mapping in `scripts/clerk/exchange/body.rs` (mapping Clerk `org_role` values such as `org:admin` / `org:member` onto your app's own Kumi roles).
- Additional user or organization columns on `clerk_users` / `clerk_orgs` synced from the webhook payload.
- Additional Clerk webhook event kinds (`organization.created`, `organization.updated`) in `scripts/clerk/webhook/body.rs`.

Keep: RS256 signature verification via `verify_rs256_jwt_with_leeway`, `secret = true` on the `token` input so bearer JWTs are never recorded in call logs, `[webhook]` signature verification on `clerk/webhook`, and idempotent event recording in `clerk_webhook_events`.
