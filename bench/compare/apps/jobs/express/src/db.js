import knex from "knex";

/**
 * Open the database: one connection per process, with the settings every connection of this app uses.
 * The queue shares this connection, which is what lets a job be queued inside a request's transaction.
 */
export function open(filename) {
  return knex({
    client: "better-sqlite3",
    connection: { filename },
    useNullAsDefault: true,
    pool: {
      min: 1,
      max: 1,
      afterCreate(connection, done) {
        connection.pragma("journal_mode = WAL");
        connection.pragma("synchronous = NORMAL");
        connection.pragma("foreign_keys = ON");
        connection.pragma("busy_timeout = 5000");
        done(null, connection);
      },
    },
  });
}

/**
 * A transaction that takes SQLite's write lock before it reads. Knex begins a SQLite transaction
 * deferred, and one that reads first fails at once (SQLITE_BUSY) when the other process wrote in
 * between. A write that changes nothing comes first, as in the queue's own adapter.
 */
export function writeTransaction(db, work) {
  return db.transaction(async (trx) => {
    await trx.raw("update accounts set id = id where 0");
    return work(trx);
  });
}

/** The server's clock in Unix milliseconds. */
export const nowMs = () => Date.now();
