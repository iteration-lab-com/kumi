import express from "express";
import { signup } from "./accounts.js";
import { requireActor } from "./auth.js";
import { request, show } from "./reports.js";

/** The routes, on an open database. The queue (QueueManager) must be initialised by the caller. */
export function createApp(db) {
  const app = express();
  app.disable("x-powered-by");
  app.use(express.json());

  app.get("/ping", (req, res) => res.json({ ok: true }));
  app.post("/signups", signup(db));
  app.post("/accounts/:id/reports", requireActor, request(db));
  app.get("/reports/:id", requireActor, show(db));

  // A body that is not JSON is the caller's mistake; anything else is ours.
  app.use((err, req, res, next) => {
    if (res.headersSent) return next(err);
    if (err.type === "entity.parse.failed" || err.status === 400) return res.status(422).json({ error: "invalid", message: "The body is not valid JSON." });
    console.error(err);
    res.status(500).json({ error: "internal", message: "Something went wrong on our side." });
  });
  return app;
}
