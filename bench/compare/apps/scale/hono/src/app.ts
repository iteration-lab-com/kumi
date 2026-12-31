import type { Database } from "bun:sqlite";
import { Hono } from "hono";
import { HTTPException } from "hono/http-exception";
import { g00 } from "./routes/g00";
import { g01 } from "./routes/g01";

export function createApp(db: Database) {
  const app = new Hono();
  app.get("/ping", (c) => c.json({ ok: true }));
  app.route("/g00", g00(db));
  app.route("/g01", g01(db));
  app.notFound((c) => c.json({ error: "not_found", message: "Not found." }, 404));
  app.onError((error, c) => {
    // A body that is not JSON: Hono's validator throws a 400. Answer it in this API's error shape.
    if (error instanceof HTTPException && error.status === 400) return c.json({ error: "invalid", message: error.message }, 422);
    console.error(error);
    return c.json({ error: "internal", message: "Something went wrong on our side." }, 500);
  });
  return app;
}
