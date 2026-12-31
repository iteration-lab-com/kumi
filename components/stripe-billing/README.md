# stripe-billing

Subscriptions through Stripe: a checkout, Stripe's billing portal, the webhook that keeps this app's picture of each subscription current, and a billing page. The files are yours now: this folder (`components/stripe-billing/`) is only the copy they were made from.

## What was added

| Script | Route | What it does |
|---|---|---|
| `stripe/checkout` | `POST /billing/checkout` | Asks Stripe for a Checkout Session for a subscription and returns its address (`{"url": "https://checkout.stripe.com/..."}`). |
| `stripe/portal` | `POST /billing/portal` | Asks Stripe for a billing portal session for the caller's customer and returns its address. |
| `stripe/webhook` | `POST /stripe/webhook` | Takes Stripe's events. The server checks the `Stripe-Signature` of every request before the script runs. |
| `stripe/billing` | `GET /billing` | The caller's subscription as Stripe last reported it, with buttons to subscribe or to manage it. |

Tables (at the end of `schema.sql`): `stripe_customers` (one Stripe customer per user), `stripe_subscriptions` (status, price, end of the current period), `stripe_events` (every event taken, so one delivered twice is handled once). `static/stripe_billing.js` (the buttons on the billing page).

## What it reaches

- `api.stripe.com`, from `stripe/checkout` and `stripe/portal`, with `STRIPE_KEY` as a Bearer token. Nothing else leaves the app.
- `STRIPE_WEBHOOK_SECRET` is only ever used to check incoming requests.
- No table of the app. The user is `cx.actor.id`; what ties a Stripe customer to a user is `stripe_customers.user_id`.

## After adding

1. **Set the two secrets** in the server's environment: `STRIPE_KEY` (a secret or restricted key) and `STRIPE_WEBHOOK_SECRET` (the signing secret of the endpoint you make in step 3). The server does not start without them. To run locally without talking to Stripe: `KUMI_HTTP=off STRIPE_WEBHOOK_SECRET=whsec_local kumi serve` (requests to Stripe are then answered by the stand-in in each spec).
2. **Set `SITE` and `PRICES`** at the top of `scripts/stripe/checkout/body.rs`, and `SITE` in `scripts/stripe/portal/body.rs`: the address your app is served at (Stripe sends the browser back there), and the ids of the Stripe prices on offer. Update the example that names `price_replace_me`.
3. **Add a webhook endpoint in Stripe** at `<SITE>/stripe/webhook`, for `checkout.session.completed`, `customer.subscription.created`, `customer.subscription.updated` and `customer.subscription.deleted`.
4. **Link to `/billing`** from your layout.
5. **Use it**: a script that is for subscribers asks the same question the billing page does. Paste the query `current` from `scripts/stripe/billing/spec.toml` (with `read = ["stripe_customers", "stripe_subscriptions"]`) and return a declared error unless the status is `active` or `trialing`.

## How it works

- **A retry is the same request to Stripe.** A caller whose answer got lost tries again, and that is a new call to this app. So `stripe/checkout` sends an `Idempotency-Key` it makes from what the checkout is about (`cx.http.key`): the user, the price, the customer if Stripe has one, and the caller's `attempt` (an id the page's script makes once for one press of the button and sends with every repeat of it; a typed client sends its own), or the hour when none came. Stripe answers a second request under the same key with the session it made for the first, so nobody gets two checkouts for one press. Keep the key when you change the script, and put into it whatever you add to the request that can differ: Stripe refuses one key for two different requests.
- **A customer per user, made by Stripe.** The first checkout of a user sends `client_reference_id=<user id>`, the same id again as `metadata[kumi_user]`, and no customer; Stripe makes the customer, and the webhook's `checkout.session.completed` carries all three, which is when `stripe_customers` gets its row. The webhook ties a customer to a user only when both names are there and agree: `client_reference_id` alone can be written by a *buyer* (a Stripe Payment Link takes `?client_reference_id=` in its address), metadata only by a request made with your secret key. So an account that also sells through payment links cannot have a buyer tie their customer to someone else's user. Keep the check if you change the script. Later checkouts name the customer. So `stripe/checkout` writes nothing, and there is no state in which this app has a customer Stripe does not, or two for one user.
- **The webhook is the only writer of subscription state.** What the billing page shows is what Stripe last said, not what a browser claimed after a redirect. Coming back from a checkout, a user may be a moment ahead of the webhook: the page says so (`?checkout=done`).
- **Events arrive twice and out of order.** `stripe_events` makes a repeated event a no-op, and a subscription row is only changed by an event newer than the one it was taken from (`updated_ms` is the event's own `created`).
- **Unknown events are answered with success.** An error would make Stripe retry for days.
- **Tests never call Stripe.** Each example says what Stripe answers (`http = [...]`), the property test also tries `500` and no answer, and the webhook's examples are signed by the test with a test secret and put through the server's own check.

## What is safe to change

- `PRICES`, `SITE`, the texts, the page. More than one plan: list the prices, and give the page a button per plan that posts `{"price": "price_..."}`.
- What a subscription unlocks: add columns to `stripe_subscriptions` (a plan name, seats) and fill them in `subscription()` in `webhook/body.rs` from the event (`cx.payload.text("data.object...")`).
- More events: add a `match` arm in `webhook/body.rs` and select the event in Stripe.
- One-time payments: `mode=payment` in `checkout/body.rs`, and handle `checkout.session.completed` for them.

Keep: `[webhook]` in `stripe/webhook/spec.toml` (without it anyone can post events), the `seen` check, the list of allowed prices (a browser must not choose what is on offer), and the examples that prove each.
