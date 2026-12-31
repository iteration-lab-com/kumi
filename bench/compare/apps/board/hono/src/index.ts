import { createApp } from "./app";
import { open } from "./db";

const app = createApp(open(process.env.DB ?? "compare.db"));

// Bun serves the default export, and hands the server to `fetch` as its second argument (Hono's `c.env`).
export default {
  hostname: "127.0.0.1",
  port: Number(process.env.PORT ?? 3000),
  fetch: app.fetch,
};
