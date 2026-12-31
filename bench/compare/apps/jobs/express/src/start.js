// Everything on one server: the web process (or, with --cluster, one per hardware thread) and the
// queue's worker process, under this parent. It stops both when it is stopped, and stops when
// either of them ends.
import { spawn } from "node:child_process";

const web = process.argv.includes("--cluster") ? "src/cluster.js" : "src/server.js";
const children = [web, "src/worker.js"].map((script) => spawn(process.execPath, [script], { stdio: "inherit" }));
let stopping = false;

function stop(code) {
  if (stopping) return;
  stopping = true;
  for (const child of children) child.kill("SIGTERM");
  process.exitCode = code;
}

for (const child of children) child.on("exit", (code) => stop(code ?? 1));
process.on("SIGTERM", () => stop(0));
process.on("SIGINT", () => stop(0));
