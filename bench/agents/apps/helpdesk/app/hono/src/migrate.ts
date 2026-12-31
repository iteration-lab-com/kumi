import type { Database } from "bun:sqlite";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { open } from "./db";

const DIR = join(import.meta.dir, "..", "migrations");

/**
 * Bring a database up to date: apply every file in migrations/ it has not seen, in name order.
 * Each file runs in one transaction with foreign keys unenforced (so a table can be rebuilt),
 * and is rolled back if it leaves a row pointing at nothing. Returns the names it applied.
 */
export function migrate(db: Database): string[] {
  db.run("PRAGMA foreign_keys = OFF");
  db.run("CREATE TABLE IF NOT EXISTS schema_migrations (name TEXT PRIMARY KEY, applied_ms INTEGER NOT NULL)");
  const seen = new Set(db.query<{ name: string }, []>("SELECT name FROM schema_migrations").all().map((row) => row.name));
  const applied: string[] = [];
  const names = readdirSync(DIR).filter((name) => name.endsWith(".sql")).sort();
  for (const name of names) {
    if (seen.has(name)) continue;
    db.transaction(() => {
      db.run(readFileSync(join(DIR, name), "utf8"));
      const broken = db.query("PRAGMA foreign_key_check").all();
      if (broken.length > 0) throw new Error(`${name} leaves ${broken.length} rows that point at nothing`);
      db.query("INSERT INTO schema_migrations (name, applied_ms) VALUES (?1, ?2)").run(name, Date.now());
    }).immediate();
    applied.push(name);
  }
  db.run("PRAGMA foreign_keys = ON");
  return applied;
}

if (import.meta.main) {
  const applied = migrate(open(process.env.DB ?? "helpdesk.db"));
  console.log(applied.length > 0 ? `applied ${applied.join(", ")}` : "nothing to apply");
}
