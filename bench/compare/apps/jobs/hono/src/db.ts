import { Database } from "bun:sqlite";

/** Open the database with the settings every connection of this app uses. */
export function open(path: string): Database {
  const db = new Database(path);
  db.run("PRAGMA journal_mode = WAL");
  db.run("PRAGMA synchronous = NORMAL");
  db.run("PRAGMA foreign_keys = ON");
  db.run("PRAGMA busy_timeout = 5000");
  return db;
}

/** The server's clock in Unix milliseconds. */
export const nowMs = () => Date.now();
