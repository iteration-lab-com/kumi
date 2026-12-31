import { openDb, runJobBatch } from "./db";
import { createApp, TicketHub } from "./desk";

const port = Number(process.env.PORT || 3000);
const dbPath = process.env.DB || "desk.db";
const runWorker = process.env.DESK_WORKER !== "0";
const reusePort = process.env.DESK_REUSE_PORT === "1";

const db = openDb(dbPath);
const hub = new TicketHub();

let scheduled = false;
function drain() {
  scheduled = false;
  try {
    if (runJobBatch(db, 64) > 0) {
      scheduleDrain();
    }
  } catch {
    // Retry on next poll tick if SQLite is momentarily busy.
  }
}

function scheduleDrain() {
  if (!runWorker || scheduled) return;
  scheduled = true;
  setImmediate(drain);
}

const timer = runWorker ? setInterval(() => scheduleDrain(), 20) : null;

const app = createApp(db, hub, {
  onJobQueued: () => scheduleDrain(),
});

const server = Bun.serve({
  hostname: "127.0.0.1",
  port,
  reusePort,
  fetch: app.fetch,
});

function stop() {
  if (timer) clearInterval(timer);
  server.stop();
  db.close();
  process.exit(0);
}

process.on("SIGINT", stop);
process.on("SIGTERM", stop);
