// Create the queue's two tables in the database named in DB where they are missing: `node migrate.mjs`,
// once per database. build.sh copies it into .next/standalone, whose packages it uses.
import { KnexQueueSchemaService } from "@boringnode/queue/drivers/knex_adapter";
import knex from "knex";

const db = knex({ client: "better-sqlite3", connection: { filename: process.env.DB || "compare.db" }, useNullAsDefault: true });
const schema = new KnexQueueSchemaService(db);
if (!(await db.schema.hasTable("queue_jobs"))) await schema.createJobsTable();
if (!(await db.schema.hasTable("queue_schedules"))) await schema.createSchedulesTable();
await db.destroy();
