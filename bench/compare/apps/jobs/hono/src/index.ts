import { createApp } from "./app";
import { open } from "./db";
import { queues, startWorkers } from "./jobs";

// One process: the server, the queues and their workers. The queue keeps its jobs in the app's database file.
const path = process.env.DB ?? "compare.db";
const db = open(path);
const q = queues(path);
const stopWorkers = await startWorkers(db, q);
const app = createApp(db, q);

process.on("SIGTERM", async () => {
  await stopWorkers();
  process.exit(0);
});

export default {
  hostname: "127.0.0.1",
  port: Number(process.env.PORT ?? 3000),
  fetch: app.fetch,
};
