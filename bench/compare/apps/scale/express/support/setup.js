// What every test file shares: the app on a new in-memory database with the test's own rows.
// It is outside test/ because Node's test runner runs every file in that folder as a test file.
const fs = require("node:fs");
const path = require("node:path");
const request = require("supertest");
const { createApp } = require("../src/app");
const { open } = require("../src/db");

const SCHEMA = fs.readFileSync(path.join(__dirname, "..", "schema.sql"), "utf8");

function setup(seed = "") {
  const db = open(":memory:");
  db.exec(SCHEMA);
  db.exec(seed);
  const app = createApp(db);
  return {
    /** One value straight from the database, to see what a request left behind. */
    value: (sql) => db.prepare(sql).pluck().get(),
    get: (url) => request(app).get(url).set("Accept", "application/json"),
    post(url, actor, body) {
      const req = request(app).post(url);
      return (actor === null ? req : req.set("x-kumi-actor", `${actor}:user`)).send(body);
    },
  };
}

module.exports = { setup };
