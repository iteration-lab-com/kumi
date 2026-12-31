import { Locator, QueueManager, Worker } from "@boringnode/queue";
import { knex as knexAdapter } from "@boringnode/queue/drivers/knex_adapter";
import type { Knex } from "knex";
import ReportJob from "@/jobs/report-job";
import SweepJob from "@/jobs/sweep-job";
import WelcomeJob from "@/jobs/welcome-job";
import { db } from "./db";

/**
 * The queue's configuration: jobs in the app's own database through its Knex connection. Everything
 * else is the library's default: one job at a time, a look at the queue every 2 s when idle, a job of
 * a dead worker taken again after 30 s without a sign of life.
 */
export function queueConfig(database: Knex) {
  // The job classes by name. The library finds them in files by a pattern; a built Next.js app has no such files.
  Locator.register("WelcomeJob", WelcomeJob);
  Locator.register("ReportJob", ReportJob);
  Locator.register("SweepJob", SweepJob);
  return { default: "knex", adapters: { knex: knexAdapter(database) } };
}

/** An adapter on a transaction of the app: a job dispatched `.with()` it is committed with that transaction or not at all. */
export const inTransaction = (trx: Knex.Transaction) => knexAdapter(trx);

/**
 * Start the queue in this process, from instrumentation.ts. With `work`: the worker, which runs queued
 * jobs and the schedule until the process is told to stop, and through whose manager requests dispatch.
 * Without: only the manager, for a process that dispatches jobs another process runs.
 */
export async function startQueue(work: boolean) {
  const database = db();
  const config = queueConfig(database);
  if (!work) return QueueManager.init(config);
  const worker = new Worker(config);
  await worker.init();
  // Defined at every start: a schedule that exists keeps its status and its next run.
  await SweepJob.schedule({}).id("sweep").cron("*/5 * * * * *");
  // Until SIGTERM or SIGINT; then the running job is finished and the connection closed.
  void worker
    .start(["default"])
    .then(() => QueueManager.destroy())
    .then(() => database.destroy());
}
