import knex, { type Knex } from "knex";

/**
 * Open the database: one connection per process, with the settings every connection of this app uses.
 * The queue shares this connection, which is what lets a job be queued inside a request's transaction.
 */
export function open(filename: string): Knex {
  return knex({
    client: "better-sqlite3",
    connection: { filename },
    useNullAsDefault: true,
    pool: {
      min: 1,
      max: 1,
      afterCreate(connection: { pragma(sql: string): unknown }, done: (error: Error | null, connection: unknown) => void) {
        connection.pragma("journal_mode = WAL");
        connection.pragma("synchronous = NORMAL");
        connection.pragma("foreign_keys = ON");
        connection.pragma("busy_timeout = 5000");
        done(null, connection);
      },
    },
  });
}

// On globalThis and not in a module's variable, so that the process has one connection however often
// its bundles load this module: instrumentation.ts and the Route Handlers are separate entries of the
// build, and two connections in one process would wait for each other's lock.
const shared = globalThis as { compareDb?: Knex };

/** The app's database (`DB`), opened once per process. */
export function db(): Knex {
  return (shared.compareDb ??= open(process.env.DB ?? "compare.db"));
}

/** Point the app at another database: the tests give every test its own. */
export function setDatabase(other: Knex) {
  shared.compareDb = other;
}

/**
 * A transaction that takes SQLite's write lock before it reads. Knex begins a SQLite transaction
 * deferred, and one that reads first fails at once (SQLITE_BUSY) when another process wrote in
 * between. A write that changes nothing comes first, as in the queue's own adapter.
 */
export function writeTransaction<T>(work: (trx: Knex.Transaction) => Promise<T>): Promise<T> {
  return db().transaction(async (trx) => {
    await trx.raw("update accounts set id = id where 0");
    return work(trx);
  });
}

/** The server's clock in Unix milliseconds. */
export const nowMs = () => Date.now();
