-- Outbound SMS messages sent through Twilio.
CREATE TABLE twilio_messages (
  id INTEGER PRIMARY KEY,
  sid TEXT NOT NULL UNIQUE,
  to_number TEXT NOT NULL,
  from_number TEXT NOT NULL,
  body TEXT NOT NULL,
  status TEXT NOT NULL,
  error_code TEXT NOT NULL DEFAULT '',
  created_ms INTEGER NOT NULL,
  updated_ms INTEGER NOT NULL
);
CREATE INDEX twilio_messages_to_created ON twilio_messages (to_number, created_ms);
