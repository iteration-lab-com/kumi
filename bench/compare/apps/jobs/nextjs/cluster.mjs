// One web process per hardware thread behind one port, with Node's cluster module. Each is the
// standalone server that `next build` wrote. One of them also runs the queue's worker and the
// schedule (instrumentation.ts); the others are told not to, with QUEUE_WORKER=0.
import cluster from "node:cluster";
import { availableParallelism } from "node:os";

if (cluster.isPrimary) {
  const runsQueue = new Map();
  const fork = (queue) => runsQueue.set(cluster.fork({ QUEUE_WORKER: queue ? "1" : "0" }).id, queue);
  for (let i = 0; i < availableParallelism(); i++) fork(i === 0);
  let stopping = false;
  cluster.on("exit", (worker) => {
    if (stopping) return;
    console.error(`worker ${worker.process.pid} died, starting another`);
    fork(runsQueue.get(worker.id));
  });
  process.on("SIGTERM", () => {
    stopping = true;
    for (const worker of Object.values(cluster.workers ?? {})) worker?.process.kill("SIGTERM");
  });
} else {
  await import("./.next/standalone/server.js");
}
