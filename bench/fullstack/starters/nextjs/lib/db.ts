import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import Database from "better-sqlite3";

export type Db = Database.Database;

/** Apply the files of the migrations folder this database has not seen, by name, each in a transaction. */
export function migrate(db: Db, folder: string) {
  db.exec("CREATE TABLE IF NOT EXISTS schema_migrations (name TEXT PRIMARY KEY) STRICT");
  const seen = db.prepare("SELECT 1 FROM schema_migrations WHERE name = ?").pluck();
  const record = db.prepare("INSERT INTO schema_migrations (name) VALUES (?)");
  for (const name of readdirSync(folder).filter((file) => file.endsWith(".sql")).sort()) {
    db.transaction(() => {
      if (seen.get(name)) return;
      db.exec(readFileSync(join(folder, name), "utf8"));
      record.run(name);
    }).immediate();
  }
}

/** Open a database with the settings every connection of this app uses, and bring its schema up to date. */
export function open(path: string): Db {
  const db = new Database(path);
  db.pragma("journal_mode = WAL");
  db.pragma("synchronous = NORMAL");
  db.pragma("foreign_keys = ON");
  db.pragma("busy_timeout = 5000");
  migrate(db, process.env.MIGRATIONS ?? join(/* turbopackIgnore: true */ process.cwd(), "migrations"));
  return db;
}

// One connection per process, kept on globalThis: the bundler may give routes and pages their own copy of a module.
const store = globalThis as typeof globalThis & { appDb?: Db };

/** The app's database: the file $DB, opened at the first call. Tests get a new one in memory (`useDb`). */
export function db(): Db {
  return (store.appDb ??= open(process.env.DB ?? "dev.db"));
}

/** For tests: use this database from now on. */
export function useDb(next: Db) {
  store.appDb = next;
}
