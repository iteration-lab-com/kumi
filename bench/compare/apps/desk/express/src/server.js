const { openDb, runJobBatch } = require("./db");
const { createApp, TicketHub } = require("./desk");

const port = Number(process.env.PORT || 3000);
const dbPath = process.env.DB || "desk.db";
const runWorker = process.env.DESK_WORKER !== "0";

const db = openDb(dbPath);
const hub = new TicketHub();

let scheduled = false;
function drain() {
  scheduled = false;
  try {
    if (runJobBatch(db, 64) > 0) scheduleDrain();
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

const app = createApp(db, hub, { onJobQueued: () => scheduleDrain() });
const server = app.listen(port, "127.0.0.1");

function stop() {
  if (timer) clearInterval(timer);
  server.close(() => {
    db.close();
    process.exit(0);
  });
}

process.on("SIGINT", stop);
process.on("SIGTERM", stop);
