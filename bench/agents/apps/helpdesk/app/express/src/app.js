const path = require("node:path");
const express = require("express");
const { requireActor } = require("./auth");
const { Refusal, invalid, notFound } = require("./errors");
const tickets = require("./tickets");

function createApp(db) {
  const app = express();
  app.disable("x-powered-by");
  app.set("view engine", "ejs");
  app.set("views", path.join(__dirname, "..", "views"));

  app.get("/ping", (req, res) => res.json({ ok: true }));
  app.use(requireActor(db));
  app.use(express.json());
  app.use("/tickets", tickets(db));

  app.use(() => {
    throw notFound();
  });
  // eslint-disable-next-line no-unused-vars -- Express knows an error handler by its four arguments
  app.use((err, req, res, next) => {
    // A body that express.json() could not parse.
    if (err.type === "entity.parse.failed") err = invalid("the body must be JSON");
    if (err instanceof Refusal) return res.status(err.status).json({ error: err.error, message: err.message });
    console.error(err);
    res.status(500).json({ error: "internal", message: "Something went wrong on our side." });
  });
  return app;
}

module.exports = { createApp };
