import Database from "better-sqlite3";

export type Db = Database.Database;

/** Open the database with the settings every connection of this app uses. */
export function open(path: string): Db {
  const db = new Database(path);
  db.pragma("journal_mode = WAL");
  db.pragma("synchronous = NORMAL");
  db.pragma("foreign_keys = ON");
  db.pragma("busy_timeout = 5000");
  return db;
}

let current: Db | undefined;

/** The app's database (`DB`), opened at the first request that needs it. */
export function db(): Db {
  return (current ??= open(process.env.DB ?? "compare.db"));
}

/** Point the app at another database: the tests give every test its own. */
export function setDatabase(other: Db) {
  current = other;
}

/**
 * What a Route Handler prepares on a database, made once per database and reused for every request:
 * its statements and its transaction.
 */
export function prepared<T>(prepare: (db: Db) => T): () => T {
  const made = new WeakMap<Db, T>();
  return () => {
    const on = db();
    let ready = made.get(on);
    if (!ready) made.set(on, (ready = prepare(on)));
    return ready;
  };
}
