// Create the queue's tables in the database named in DB: `bun run src/migrate.ts`, once per database.
// (A server that finds them missing creates them at its start; this keeps that out of a start.)
import { shutdownManager } from "bunqueue/client";
import { queues } from "./jobs";

const q = queues(process.env.DB ?? "compare.db");
await q.sweeps.getJobCountsAsync();
shutdownManager();
