-- The Stripe customer of a user: one each. Written by the webhook when a checkout completes.
CREATE TABLE stripe_customers (
  user_id INTEGER PRIMARY KEY,
  customer TEXT NOT NULL UNIQUE,
  created_ms INTEGER NOT NULL
);

-- A subscription as Stripe last reported it. `updated_ms` is the time of the event the row
-- was taken from: an older event that arrives late changes nothing.
CREATE TABLE stripe_subscriptions (
  id INTEGER PRIMARY KEY,
  customer TEXT NOT NULL,
  subscription TEXT NOT NULL UNIQUE,
  status TEXT NOT NULL,
  price TEXT NOT NULL DEFAULT '',
  current_period_end_ms INTEGER,
  updated_ms INTEGER NOT NULL
);
CREATE INDEX stripe_subscriptions_customer ON stripe_subscriptions (customer, updated_ms);

-- Every event that was taken, so that one delivered twice is handled once.
CREATE TABLE stripe_events (
  event TEXT PRIMARY KEY,
  kind TEXT NOT NULL,
  at_ms INTEGER NOT NULL
);
