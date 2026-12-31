CREATE TABLE users (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    email TEXT NOT NULL UNIQUE,
    role TEXT NOT NULL CHECK (role IN ('customer', 'agent'))
);

CREATE TABLE tickets (
    id INTEGER PRIMARY KEY,
    customer_id INTEGER NOT NULL REFERENCES users(id),
    subject TEXT NOT NULL,
    subject_lower TEXT NOT NULL,
    body TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('open', 'closed')),
    reply_count INTEGER NOT NULL DEFAULT 0,
    created_ms INTEGER NOT NULL,
    updated_ms INTEGER NOT NULL
);

CREATE TABLE replies (
    id INTEGER PRIMARY KEY,
    ticket_id INTEGER NOT NULL REFERENCES tickets(id),
    author_id INTEGER NOT NULL REFERENCES users(id),
    body TEXT NOT NULL,
    created_ms INTEGER NOT NULL
);

CREATE TABLE notifications (
    id INTEGER PRIMARY KEY,
    ticket_id INTEGER NOT NULL REFERENCES tickets(id),
    reply_id INTEGER NOT NULL UNIQUE REFERENCES replies(id),
    recipient_email TEXT NOT NULL,
    sent_ms INTEGER NOT NULL
);

CREATE INDEX idx_tickets_customer ON tickets(customer_id, updated_ms DESC, id DESC);
CREATE INDEX idx_tickets_status_updated ON tickets(status, updated_ms DESC, id DESC);
CREATE INDEX idx_tickets_subject_lower ON tickets(subject_lower, id DESC);
CREATE INDEX idx_replies_ticket ON replies(ticket_id, id);
CREATE INDEX idx_notifications_ticket ON notifications(ticket_id);
