// One server process per hardware thread on the same port, as Bun's guide
// "Start a cluster of HTTP servers" shows: the kernel spreads connections over them (SO_REUSEPORT, Linux).
import { spawn } from "bun";

const servers = Array.from({ length: navigator.hardwareConcurrency }, () =>
  spawn({
    cmd: [process.execPath, new URL("./index.ts", import.meta.url).pathname],
    env: { ...process.env, REUSE_PORT: "1" },
    stdout: "inherit",
    stderr: "inherit",
    stdin: "inherit",
  }),
);

function stop() {
  for (const server of servers) server.kill();
}

process.on("SIGINT", stop);
process.on("SIGTERM", stop);
process.on("exit", stop);
await Promise.all(servers.map((server) => server.exited));
