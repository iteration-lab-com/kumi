const cluster = require("node:cluster");
const os = require("node:os");

if (cluster.isPrimary) {
  const n = Math.max(1, os.availableParallelism());
  for (let i = 0; i < n; i++) {
    cluster.fork({ DESK_WORKER: i === 0 ? "1" : "0" });
  }
  const stop = () => {
    for (const id of Object.keys(cluster.workers)) {
      cluster.workers[id].kill();
    }
    process.exit(0);
  };
  process.on("SIGINT", stop);
  process.on("SIGTERM", stop);
} else {
  require("./server");
}
