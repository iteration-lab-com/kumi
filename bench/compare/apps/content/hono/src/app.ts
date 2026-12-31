import type { Database } from "bun:sqlite";
import { Hono } from "hono";
import { serveStatic } from "hono/bun";
import { site } from "./site";
import { errorPage } from "./views";

export function createApp(db: Database) {
  const app = new Hono();
  app.get("/ping", (c) => c.json({ ok: true }));
  // static/site.css at /static/site.css, as Hono's Bun guide serves static files.
  app.use("/static/*", serveStatic({ root: "./" }));
  app.route("/", site(db));
  app.notFound((c) => c.html(errorPage("Not found", "This page does not exist."), 404));
  app.onError((error, c) => {
    console.error(error);
    return c.html(errorPage("Error", "Something went wrong on our side."), 500);
  });
  return app;
}
