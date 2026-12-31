/**
 * Called once when the server starts, before it answers anything: the place the Next.js documentation
 * names for a worker that needs a long-running process. It starts the queue: the worker and the
 * schedule in this process, or (QUEUE_WORKER=0, set by cluster.mjs for all workers but one) only the
 * manager that requests dispatch through.
 */
export async function register() {
  if (process.env.NEXT_RUNTIME !== "nodejs") return;
  const { startQueue } = await import("./lib/queue");
  await startQueue(process.env.QUEUE_WORKER !== "0");
}
