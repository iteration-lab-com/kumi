// One web process per hardware thread behind one port, with Node's cluster module.
import cluster from "node:cluster";
import { availableParallelism } from "node:os";

if (cluster.isPrimary) {
  for (let i = 0; i < availableParallelism(); i++) cluster.fork();
  let stopping = false;
  cluster.on("exit", (worker) => {
    if (stopping) return;
    console.error(`worker ${worker.process.pid} died, starting another`);
    cluster.fork();
  });
  process.on("SIGTERM", () => {
    stopping = true;
    for (const worker of Object.values(cluster.workers)) worker.process.kill("SIGTERM");
  });
} else {
  await import("./server.js");
}
