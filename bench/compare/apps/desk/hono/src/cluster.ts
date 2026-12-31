import { availableParallelism } from "node:os";

const workers = Math.max(1, availableParallelism());
const procs: ReturnType<typeof Bun.spawn>[] = [];

for (let i = 0; i < workers; i++) {
  procs.push(
    Bun.spawn(["bun", "run", "src/index.ts"], {
      env: {
        ...process.env,
        DESK_REUSE_PORT: "1",
        DESK_WORKER: i === 0 ? "1" : "0",
      },
      stdout: "inherit",
      stderr: "inherit",
    })
  );
}

function shutdown() {
  for (const p of procs) p.kill();
  process.exit(0);
}

process.on("SIGINT", shutdown);
process.on("SIGTERM", shutdown);

await Promise.all(procs.map((p) => p.exited));
