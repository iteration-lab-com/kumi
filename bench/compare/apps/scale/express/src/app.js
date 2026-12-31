const express = require("express");
const g00 = require("./routes/g00");
const g01 = require("./routes/g01");

function createApp(db) {
  const app = express();
  app.disable("x-powered-by");

  app.get("/ping", (req, res) => res.json({ ok: true }));
  app.use("/g00", g00(db));
  app.use("/g01", g01(db));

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
