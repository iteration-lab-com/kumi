import { Database } from "bun:sqlite";

export function openDb(path: string): Database {
  const db = new Database(path);
  db.exec("PRAGMA journal_mode = WAL;");
  db.exec("PRAGMA synchronous = NORMAL;");
  db.exec("PRAGMA foreign_keys = ON;");
  db.exec("PRAGMA busy_timeout = 5000;");
  db.exec(`
    CREATE TABLE IF NOT EXISTS desk_jobs (
      id INTEGER PRIMARY KEY,
      ticket_id INTEGER NOT NULL,
      reply_id INTEGER NOT NULL UNIQUE,
      done_ms INTEGER
    );
    CREATE INDEX IF NOT EXISTS idx_desk_jobs_pending ON desk_jobs(id) WHERE done_ms IS NULL;
  `);
  return db;
}

export function runJobBatch(db: Database, limit = 64): number {
  const pending = db
    .query<{ id: number; ticket_id: number; reply_id: number }, [number]>(
      "SELECT id, ticket_id, reply_id FROM desk_jobs WHERE done_ms IS NULL ORDER BY id LIMIT ?"
    )
    .all(limit);
  if (pending.length === 0) return 0;

  const lookup = db.query<{ customer_email: string; author_role: string }, [number, number]>(
    `SELECT users.email AS customer_email, authors.role AS author_role
     FROM replies
     JOIN tickets ON tickets.id = replies.ticket_id
     JOIN users ON users.id = tickets.customer_id
     JOIN users AS authors ON authors.id = replies.author_id
     WHERE replies.id = ? AND replies.ticket_id = ?`
  );
  const insertNotif = db.query(
    `INSERT INTO notifications (ticket_id, reply_id, recipient_email, sent_ms)
     VALUES (?, ?, ?, ?) ON CONFLICT(reply_id) DO NOTHING`
  );
  const markDone = db.query("UPDATE desk_jobs SET done_ms = ? WHERE id = ?");

  const tx = db.transaction(() => {
    const now = Date.now();
    for (const job of pending) {
      const target = lookup.get(job.reply_id, job.ticket_id);
      if (target) {
        const recipient = target.author_role === "agent" ? target.customer_email : "support@example.com";
        insertNotif.run(job.ticket_id, job.reply_id, recipient, now);
      }
      markDone.run(now, job.id);
    }
  });
  tx.immediate();
  return pending.length;
}
