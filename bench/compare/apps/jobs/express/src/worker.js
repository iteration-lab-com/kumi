// The worker process: runs queued jobs and the schedule. One per database.
import { Worker, QueueManager } from "@boringnode/queue";
import { open } from "./db.js";
import SweepJob from "./jobs/sweep_job.js";
import { queueConfig } from "./queue.js";

const db = open(process.env.DB || "compare.db");
const config = queueConfig(db);
const worker = new Worker(config);
await worker.init();
// Defined at every start: a schedule that exists keeps its status and its next run.
await SweepJob.schedule({}).id("sweep").cron("*/5 * * * * *");
await worker.start(["default"]); // until SIGTERM or SIGINT, then the running job is finished
await QueueManager.destroy();
await db.destroy();
