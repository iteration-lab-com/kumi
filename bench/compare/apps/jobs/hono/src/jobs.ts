// The background work: the welcome mail, the report and the sweep, as bunqueue queues and workers
// inside this process (its embedded mode), with the queue's tables in the app's database file.
import type { Database } from "bun:sqlite";
import { Queue, Worker, shutdownManager } from "bunqueue/client";
import nodemailer, { type Transporter } from "nodemailer";
import { nowMs } from "./db";

const CUTOFF_MS = 1_787_408_000_000; // 30 days before T0 of the seed

/**
 * bunqueue buffers new jobs for about 10 ms before it writes them, and a process killed in that time
 * loses them. Its production guide says to mark jobs that cannot be made again as durable: such a job
 * is committed to SQLite before `add()` resolves.
 */
export const DURABLE = { durable: true } as const;

export type WelcomeJob = { accountId: number };
export type ReportJob = { reportId: number };
type Account = { id: number; email: string; name: string };

/** The three queues. With a path they keep their jobs in that SQLite file; without one, in memory. */
export function queues(dataPath?: string) {
  const storage = { embedded: true, ...(dataPath ? { dataPath } : {}) } as const;
  return {
    storage,
    welcome: new Queue<WelcomeJob>("welcome", storage),
    reports: new Queue<ReportJob>("reports", storage),
    sweeps: new Queue<Record<string, never>>("sweeps", storage),
  };
}
export type Queues = ReturnType<typeof queues>;

/** The SMTP server named in SMTP_HOST and SMTP_PORT: no TLS and no sign-in. */
export function smtp(): Transporter {
  return nodemailer.createTransport({ host: process.env.SMTP_HOST ?? "127.0.0.1", port: Number(process.env.SMTP_PORT ?? 25), secure: false });
}

/** Send the welcome mail of a new account, then note that it was sent. */
export async function sendWelcome(db: Database, mailer: Transporter, accountId: number) {
  const account = db.query<Account, [number]>("SELECT id, email, name FROM accounts WHERE id = ?1").get(accountId);
  if (!account) return;
  await mailer.sendMail({
    from: "welcome@example.com",
    to: account.email,
    subject: `Welcome, ${account.name}`,
    headers: { "X-Account": String(account.id) },
    text: `Hello ${account.name}, your account ${account.id} is ready.`,
  });
  db.query("UPDATE accounts SET welcomed = 1 WHERE id = ?1").run(account.id);
}

/** Compute a report in one transaction: its account, the count and sum of the account's orders, the update. */
export function computeReport(db: Database, reportId: number) {
  db.transaction(() => {
    const report = db.query<{ account_id: number }, [number]>("SELECT account_id FROM reports WHERE id = ?1").get(reportId);
    if (!report) return;
    const totals = db.query<{ orders: number; total: number }, [number]>("SELECT COUNT(*) AS orders, COALESCE(SUM(amount), 0) AS total FROM orders WHERE account_id = ?1").get(report.account_id)!;
    db.query("UPDATE reports SET orders = ?1, total = ?2, status = 'done', done_ms = ?3, runs = runs + 1 WHERE id = ?4").run(totals.orders, totals.total, nowMs(), reportId);
  }).immediate();
}

/** Mark the accounts last seen before the cut-off as dormant and record the run. Returns how many it marked. */
export function sweep(db: Database): number {
  return db
    .transaction(() => {
      const marked = db.query("UPDATE accounts SET dormant = 1 WHERE dormant = 0 AND last_seen_ms < ?1").run(CUTOFF_MS).changes;
      db.query("INSERT INTO sweeps (ran_ms, marked) VALUES (?1, ?2)").run(nowMs(), marked);
      return marked;
    })
    .immediate();
}

/** Start a worker per queue and the schedule of the sweep. Returns what stops them. */
export async function startWorkers(db: Database, q: Queues, mailer: Transporter = smtp()) {
  const workers = [
    new Worker<WelcomeJob>("welcome", async (job) => sendWelcome(db, mailer, job.data.accountId), q.storage),
    new Worker<ReportJob>("reports", async (job) => computeReport(db, job.data.reportId), q.storage),
    new Worker("sweeps", async () => sweep(db), q.storage),
  ];
  for (const worker of workers) worker.on("error", (error) => console.error(error));
  await q.sweeps.upsertJobScheduler("sweep", { every: 5000 }, { name: "sweep", data: {} });
  return async () => {
    await Promise.all(workers.map((worker) => worker.close()));
    shutdownManager();
  };
}
