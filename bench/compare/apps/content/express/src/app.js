const path = require("node:path");
const express = require("express");
const site = require("./site");

function createApp(db) {
  const app = express();
  app.disable("x-powered-by");
  app.set("view engine", "ejs");
  app.set("views", path.join(__dirname, "..", "views"));
  /** Unix milliseconds as the UTC date, `2026-09-22`, for the views. */
  app.locals.date = (ms) => new Date(ms).toISOString().slice(0, 10);

  app.get("/ping", (req, res) => res.json({ ok: true }));
  // public/site.css at /site.css
  app.use(express.static(path.join(__dirname, "..", "public")));
  app.use(site(db));

  app.use((req, res) => res.status(404).render("error", { title: "Not found", message: "This page does not exist." }));
  // eslint-disable-next-line no-unused-vars -- Express knows an error handler by its four arguments
  app.use((err, req, res, next) => {
    console.error(err);
    res.status(500).render("error", { title: "Error", message: "Something went wrong on our side." });
  });
  return app;
}

module.exports = { createApp };
