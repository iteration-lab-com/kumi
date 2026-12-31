import { knex as knexAdapter, KnexQueueSchemaService } from "@boringnode/queue/drivers/knex_adapter";
import nodemailer from "nodemailer";

/**
 * The queue's configuration, the same in the web process (which only dispatches) and in the worker
 * process: jobs in the app's own database through its Knex connection, the job classes of src/jobs,
 * each created with the database and the mail transport. Everything else is the library's default:
 * one job at a time, a look at the queue every 2 s when idle, a job of a dead worker taken again
 * after 30 s without a sign of life.
 */
export function queueConfig(db, mailer = smtp()) {
  return {
    default: "knex",
    adapters: { knex: knexAdapter(db) },
    locations: ["./src/jobs/*.js"],
    jobFactory: (JobClass) => new JobClass({ db, mailer }),
  };
}

/** An adapter on a transaction of the app: a job dispatched `.with()` it is committed with that transaction or not at all. */
export const inTransaction = (trx) => knexAdapter(trx);

/** The SMTP server named in SMTP_HOST and SMTP_PORT: no TLS and no sign-in. */
export function smtp() {
  return nodemailer.createTransport({ host: process.env.SMTP_HOST || "127.0.0.1", port: Number(process.env.SMTP_PORT || 25), secure: false });
}

/** Create the queue's two tables where they are missing. */
export async function migrate(db) {
  const schema = new KnexQueueSchemaService(db);
  if (!(await db.schema.hasTable("queue_jobs"))) await schema.createJobsTable();
  if (!(await db.schema.hasTable("queue_schedules"))) await schema.createSchedulesTable();
}
