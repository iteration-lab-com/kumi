import type { Database } from "bun:sqlite";
import { Hono } from "hono";
import { HTTPException } from "hono/http-exception";
import { type Env, requireActor } from "./auth";
import { invalid, notFound } from "./errors";
import { tickets } from "./tickets";

export function createApp(db: Database) {
  const app = new Hono<Env>();
  app.get("/ping", (c) => c.json({ ok: true }));
  app.use(requireActor(db));
  app.route("/tickets", tickets(db));
  app.notFound(notFound);
  app.onError((error, c) => {
    // A body that is not JSON: Hono's validator throws a 400. Answer it in this API's error shape.
    if (error instanceof HTTPException && error.status === 400) return invalid(c, error.message);
    console.error(error);
    return c.json({ error: "internal", message: "Something went wrong on our side." }, 500);
  });
  return app;
}
