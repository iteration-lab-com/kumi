// The web process: answers requests and dispatches jobs. The worker process (src/worker.js) runs them.
import { QueueManager } from "@boringnode/queue";
import { createApp } from "./app.js";
import { open } from "./db.js";
import { queueConfig } from "./queue.js";

const db = open(process.env.DB || "compare.db");
await QueueManager.init(queueConfig(db));
const port = Number(process.env.PORT || 3000);
const server = createApp(db).listen(port, "127.0.0.1", () => console.log(`listening on http://127.0.0.1:${port}`));

process.on("SIGTERM", () => {
  server.close(async () => {
    await QueueManager.destroy();
    await db.destroy();
    process.exit(0);
  });
});
