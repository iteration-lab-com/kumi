CREATE TABLE teams (
    id INTEGER PRIMARY KEY,
    slug TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    created_at INTEGER NOT NULL
);

CREATE TABLE users (
    id INTEGER PRIMARY KEY,
    email TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    avatar_color TEXT NOT NULL,
    created_at INTEGER NOT NULL
);

CREATE TABLE team_members (
    team_id INTEGER NOT NULL REFERENCES teams(id),
    user_id INTEGER NOT NULL REFERENCES users(id),
    role TEXT NOT NULL CHECK (role IN ('admin', 'member', 'viewer')),
    PRIMARY KEY (team_id, user_id)
);

CREATE INDEX idx_team_members_user ON team_members(user_id, team_id);

CREATE TABLE boards (
    id INTEGER PRIMARY KEY,
    team_id INTEGER NOT NULL REFERENCES teams(id),
    slug TEXT NOT NULL,
    name TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    UNIQUE (team_id, slug)
);

CREATE INDEX idx_boards_team ON boards(team_id, id);

CREATE TABLE columns (
    id INTEGER PRIMARY KEY,
    board_id INTEGER NOT NULL REFERENCES boards(id),
    slug TEXT NOT NULL,
    name TEXT NOT NULL,
    position INTEGER NOT NULL,
    wip_limit INTEGER NOT NULL DEFAULT 0,
    UNIQUE (board_id, slug)
);

CREATE INDEX idx_columns_board_pos ON columns(board_id, position);

CREATE TABLE cards (
    id INTEGER PRIMARY KEY,
    team_id INTEGER NOT NULL REFERENCES teams(id),
    board_id INTEGER NOT NULL REFERENCES boards(id),
    column_id INTEGER NOT NULL REFERENCES columns(id),
    title TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    priority TEXT NOT NULL DEFAULT 'medium' CHECK (priority IN ('low', 'medium', 'high', 'urgent')),
    assignee_id INTEGER REFERENCES users(id),
    position INTEGER NOT NULL,
    version INTEGER NOT NULL DEFAULT 1,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    client_sent_at INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX idx_cards_board_col_pos ON cards(board_id, column_id, position, id);
CREATE INDEX idx_cards_board_updated ON cards(board_id, updated_at DESC, id DESC);
CREATE INDEX idx_cards_board_priority ON cards(board_id, priority, id);
CREATE INDEX idx_cards_board_assignee ON cards(board_id, assignee_id, id);
CREATE INDEX idx_cards_team_id ON cards(team_id, id);

CREATE VIRTUAL TABLE cards_fts USING fts5(
    title,
    description,
    content='cards',
    content_rowid='id'
);

CREATE TRIGGER cards_fts_insert AFTER INSERT ON cards BEGIN
    INSERT INTO cards_fts(rowid, title, description) VALUES (new.id, new.title, new.description);
END;

CREATE TRIGGER cards_fts_delete AFTER DELETE ON cards BEGIN
    INSERT INTO cards_fts(cards_fts, rowid, title, description) VALUES ('delete', old.id, old.title, old.description);
END;

CREATE TRIGGER cards_fts_update AFTER UPDATE OF title, description ON cards BEGIN
    INSERT INTO cards_fts(cards_fts, rowid, title, description) VALUES ('delete', old.id, old.title, old.description);
    INSERT INTO cards_fts(rowid, title, description) VALUES (new.id, new.title, new.description);
END;

CREATE TABLE card_comments (
    id INTEGER PRIMARY KEY,
    team_id INTEGER NOT NULL REFERENCES teams(id),
    card_id INTEGER NOT NULL REFERENCES cards(id) ON DELETE CASCADE,
    author_id INTEGER NOT NULL REFERENCES users(id),
    body TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    client_sent_at INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX idx_card_comments_card ON card_comments(card_id, id DESC);

CREATE TABLE audit_log (
    id INTEGER PRIMARY KEY,
    team_id INTEGER NOT NULL REFERENCES teams(id),
    board_id INTEGER NOT NULL REFERENCES boards(id),
    card_id INTEGER,
    actor_id INTEGER NOT NULL REFERENCES users(id),
    action TEXT NOT NULL,
    detail TEXT NOT NULL,
    created_at INTEGER NOT NULL
);

CREATE INDEX idx_audit_log_board ON audit_log(board_id, id DESC);
CREATE INDEX idx_audit_log_card ON audit_log(card_id, id DESC);

CREATE TABLE board_presence (
    board_id INTEGER NOT NULL REFERENCES boards(id),
    session_key TEXT NOT NULL,
    user_id INTEGER NOT NULL REFERENCES users(id),
    user_name TEXT NOT NULL,
    avatar_color TEXT NOT NULL,
    active_card_id INTEGER,
    last_seen_at INTEGER NOT NULL,
    PRIMARY KEY (board_id, session_key)
);

CREATE INDEX idx_board_presence_board_seen ON board_presence(board_id, last_seen_at DESC);

CREATE TABLE webhook_dispatches (
    id INTEGER PRIMARY KEY,
    team_id INTEGER NOT NULL REFERENCES teams(id),
    board_id INTEGER NOT NULL REFERENCES boards(id),
    card_id INTEGER,
    event_type TEXT NOT NULL,
    payload TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('delivered', 'failed')),
    attempts INTEGER NOT NULL DEFAULT 1,
    created_at INTEGER NOT NULL,
    processed_at INTEGER NOT NULL
);

CREATE INDEX idx_webhook_dispatches_board ON webhook_dispatches(board_id, id DESC);
