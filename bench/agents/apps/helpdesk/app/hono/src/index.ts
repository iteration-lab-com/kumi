import { createApp } from "./app";
import { open } from "./db";

const app = createApp(open(process.env.DB ?? "helpdesk.db"));

// Bun serves the default export. REUSE_PORT is set by cluster.ts, which starts one of these per core.
export default {
  hostname: "127.0.0.1",
  port: Number(process.env.PORT ?? 3000),
  reusePort: process.env.REUSE_PORT === "1",
  fetch: app.fetch,
};
