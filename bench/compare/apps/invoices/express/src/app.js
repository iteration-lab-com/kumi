const path = require("node:path");
const express = require("express");
const invoices = require("./invoices");

const format = new Intl.NumberFormat("en-US", { minimumFractionDigits: 2, maximumFractionDigits: 2 });

function createApp(db) {
  const app = express();
  app.disable("x-powered-by");
  app.set("view engine", "ejs");
  app.set("views", path.join(__dirname, "..", "views"));
  /** Integer cents as `1,234.50`, for the views. */
  app.locals.money = (cents) => format.format(cents / 100);

  app.get("/ping", (req, res) => res.json({ ok: true }));
  app.use("/invoices", invoices(db));

  app.use((req, res) => res.status(404).json({ error: "not_found", message: "Not found." }));
  // eslint-disable-next-line no-unused-vars -- Express knows an error handler by its four arguments
  app.use((err, req, res, next) => {
    // A body that express.json() could not parse.
    if (err.type === "entity.parse.failed") return res.status(422).json({ error: "invalid", message: "the body must be JSON" });
    console.error(err);
    res.status(500).json({ error: "internal", message: "Something went wrong on our side." });
  });
  return app;
}

module.exports = { createApp };
