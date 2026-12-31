// One worker per hardware thread behind one port, with Node's cluster module. Each worker is the
// standalone server that `next build` wrote. The primary also passes every change of a board from
// the worker that made it to the other workers, so that each can tell the pages it holds open
// (see lib/hub.ts).
import cluster from "node:cluster";
import { availableParallelism } from "node:os";

if (cluster.isPrimary) {
  for (let i = 0; i < availableParallelism(); i++) cluster.fork();
  cluster.on("message", (from, message) => {
    if (message?.type !== "board-change") return;
    for (const worker of Object.values(cluster.workers ?? {})) {
      if (worker && worker !== from && worker.isConnected()) worker.send(message);
    }
  });
  let stopping = false;
  cluster.on("exit", (worker) => {
    if (stopping) return;
    console.error(`worker ${worker.process.pid} died, starting another`);
    cluster.fork();
  });
  process.on("SIGTERM", () => {
    stopping = true;
    for (const worker of Object.values(cluster.workers ?? {})) worker?.process.kill("SIGTERM");
  });
} else {
  await import("./.next/standalone/server.js");
}
