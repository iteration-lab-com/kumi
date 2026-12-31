const fs = require("node:fs");
const path = require("node:path");
const { open } = require("./db");

const DIR = path.join(__dirname, "..", "migrations");

/**
 * Bring a database up to date: apply every file in migrations/ it has not seen, in name order.
 * Each file runs in one transaction with foreign keys unenforced (so a table can be rebuilt),
 * and is rolled back if it leaves a row pointing at nothing. Returns the names it applied.
 */
function migrate(db) {
  db.pragma("foreign_keys = OFF");
  db.exec("CREATE TABLE IF NOT EXISTS schema_migrations (name TEXT PRIMARY KEY, applied_ms INTEGER NOT NULL)");
  const seen = new Set(db.prepare("SELECT name FROM schema_migrations").pluck().all());
  const applied = [];
  const names = fs.readdirSync(DIR).filter((name) => name.endsWith(".sql")).sort();
  for (const name of names) {
    if (seen.has(name)) continue;
    db.transaction(() => {
      db.exec(fs.readFileSync(path.join(DIR, name), "utf8"));
      const broken = db.pragma("foreign_key_check");
      if (broken.length > 0) throw new Error(`${name} leaves ${broken.length} rows that point at nothing`);
      db.prepare("INSERT INTO schema_migrations (name, applied_ms) VALUES (?, ?)").run(name, Date.now());
    }).immediate();
    applied.push(name);
  }
  db.pragma("foreign_keys = ON");
  return applied;
}

module.exports = { migrate };

if (require.main === module) {
  const applied = migrate(open(process.env.DB || "helpdesk.db"));
  console.log(applied.length > 0 ? `applied ${applied.join(", ")}` : "nothing to apply");
}
