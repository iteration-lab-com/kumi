const Database = require("better-sqlite3");

/** Open the database with the settings every connection of this app uses. */
function open(path) {
  const db = new Database(path);
  db.pragma("journal_mode = WAL");
  db.pragma("synchronous = NORMAL");
  db.pragma("foreign_keys = ON");
  db.pragma("busy_timeout = 5000");
  return db;
}

module.exports = { open };
