// The fourteen tests of bench/compare/apps/jobs/SPEC.md, each on a fresh in-memory database with its own rows.
// Requests go through the app in-process. No worker runs here: a queued job is a row in the queue's
// table, and a job is run by creating it the way the worker does and calling execute().
import assert from "node:assert/strict";
import fs from "node:fs";
import { after, test } from "node:test";
import { QueueManager } from "@boringnode/queue";
import nodemailer from "nodemailer";
import request from "supertest";
import { createApp } from "../src/app.js";
import { open } from "../src/db.js";
import ReportJob from "../src/jobs/report_job.js";
import SweepJob from "../src/jobs/sweep_job.js";
import WelcomeJob from "../src/jobs/welcome_job.js";
import { migrate, queueConfig } from "../src/queue.js";

const SCHEMA = fs.readFileSync(new URL("../../schema.sql", import.meta.url), "utf8");

const ROWS = `
INSERT INTO accounts (id, email, name, created_ms, last_seen_ms, welcomed, dormant) VALUES
  (7, 'ada@example.com', 'Ada', 1790000000000, 1790000001000, 0, 0),
  (8, 'grace@example.com', 'Grace', 1790000000000, 1790000002000, 1, 0);
INSERT INTO orders (account_id, amount) VALUES (7, 500), (7, 1250), (7, 13500), (8, 999);
INSERT INTO reports (id, account_id, status, queued_ms, done_ms, orders, total, runs) VALUES
  (1, 7, 'queued', 1790000000000, NULL, NULL, NULL, 0),
  (2, 7, 'done', 1790000000000, 1790000000250, 20, 15250, 1),
  (3, 8, 'queued', 1790000000000, NULL, NULL, NULL, 0);
`;

const SWEPT = `
INSERT INTO accounts (id, email, name, created_ms, last_seen_ms, welcomed, dormant) VALUES
  (1, 'gone@example.com', 'Gone', 0, 1787407999999, 1, 0),
  (2, 'edge@example.com', 'Edge', 0, 1787408000000, 1, 0),
  (3, 'here@example.com', 'Here', 0, 1790000000000, 1, 0),
  (4, 'long@example.com', 'Long gone', 0, 5, 1, 0);
`;

const open_databases = [];
after(async () => {
  await QueueManager.destroy();
  for (const db of open_databases) await db.destroy();
});

async function setup(rows = ROWS) {
  const db = open(":memory:");
  open_databases.push(db);
  for (const sql of [SCHEMA, rows]) for (const statement of sql.split(";")) if (statement.trim()) await db.raw(statement);
  await migrate(db);
  // Mail is kept in memory instead of being sent: the message as it would go over the wire.
  const mailer = nodemailer.createTransport({ streamTransport: true, buffer: true, newline: "windows" });
  await QueueManager.destroy();
  await QueueManager.init(queueConfig(db, mailer));
  const app = createApp(db);
  const post = (url, actor, body) => {
    const req = request(app).post(url).set("Accept", "application/json");
    return (actor === null ? req : req.set("x-kumi-actor", `${actor}:user`)).send(body);
  };
  return {
    db,
    mailer,
    /** One value straight from the database, to see what a request or a job left behind. */
    value: async (sql) => Object.values((await db.raw(sql))[0])[0],
    /** The jobs waiting in the queue, as [name, payload]. */
    queued: async () => (await db("queue_jobs").where({ status: "pending" }).select("data")).map((row) => JSON.parse(row.data)).map((job) => [job.name, job.payload]),
    get: (url, actor) => {
      const req = request(app).get(url).set("Accept", "application/json");
      return actor === null ? req : req.set("x-kumi-actor", `${actor}:user`);
    },
    signUp: (body) => post("/signups", null, body),
    askForReport: (account, actor) => post(`/accounts/${account}/reports`, actor),
    /** Run a job as the worker does: create it with what it needs, hand it its payload, execute it. */
    run: async (JobClass, payload) => {
      const job = new JobClass({ db, mailer });
      job.$hydrate(payload, { jobId: "test", attempt: 1, queue: "default" });
      await job.execute();
    },
  };
}

test("ping answers without a caller", async () => {
  const res = await (await setup("")).get("/ping", null);
  assert.equal(res.status, 200);
  assert.equal(res.text, '{"ok":true}');
});

test("a sign-up stores the account trimmed and in lower case, not yet welcomed, and queues one welcome job without running it", async () => {
  const t = await setup();
  const before = Date.now();
  const res = await t.signUp({ email: "  Lin@Example.COM ", name: "  Lin Clark  " });
  assert.equal(res.status, 200);
  assert.equal(res.text, '{"id":9}');
  const account = await t.db("accounts").where({ id: 9 }).first();
  assert.deepEqual([account.email, account.name, account.welcomed, account.dormant], ["lin@example.com", "Lin Clark", 0, 0]);
  assert.equal(account.created_ms, account.last_seen_ms);
  assert.ok(account.created_ms >= before && account.created_ms <= Date.now());
  assert.deepEqual(await t.queued(), [["WelcomeJob", { accountId: 9 }]]);
});

test("a sign-up with an email that is taken is 409, stores nothing and queues nothing", async () => {
  const t = await setup();
  const res = await t.signUp({ email: " ADA@example.com", name: "Another Ada" });
  assert.equal(res.status, 409);
  assert.equal(res.body.error, "taken");
  assert.equal(await t.value("SELECT COUNT(*) FROM accounts"), 2);
  assert.deepEqual(await t.queued(), []);
});

test("a missing name, an email without @ and a name of 101 characters are each rejected, and nothing is queued", async () => {
  const t = await setup();
  for (const body of [{ email: "lin@example.com" }, { email: "lin.example.com", name: "Lin" }, { email: "lin@example.com", name: "x".repeat(101) }]) {
    const res = await t.signUp(body);
    assert.equal(res.status, 422, JSON.stringify(body));
    assert.equal(res.body.error, "invalid");
  }
  assert.equal(await t.value("SELECT COUNT(*) FROM accounts"), 2);
  assert.deepEqual(await t.queued(), []);
});

test("the welcome job sends one mail with the sender, recipient, subject, header and text of the specification, and sets welcomed", async () => {
  const t = await setup();
  const sent = [];
  const send = t.mailer.sendMail.bind(t.mailer);
  t.mailer.sendMail = async (message) => sent.push(await send(message));
  await t.run(WelcomeJob, { accountId: 7 });
  assert.equal(sent.length, 1);
  assert.deepEqual(sent[0].envelope, { from: "welcome@example.com", to: ["ada@example.com"] });
  const [head, text] = sent[0].message.toString().split("\r\n\r\n");
  for (const line of ["From: welcome@example.com", "To: ada@example.com", "Subject: Welcome, Ada", "X-Account: 7"]) assert.ok(head.split("\r\n").includes(line), `no line ${line} in\n${head}`);
  assert.equal(text.trim(), "Hello Ada, your account 7 is ready.");
  assert.equal(await t.value("SELECT welcomed FROM accounts WHERE id = 7"), 1);
});

test("asking for a report stores it queued with runs = 0 and queues one report job", async () => {
  const t = await setup();
  const before = Date.now();
  const res = await t.askForReport(7, 7);
  assert.equal(res.status, 200);
  assert.equal(res.text, '{"id":4}');
  const report = await t.db("reports").where({ id: 4 }).first();
  assert.deepEqual([report.account_id, report.status, report.runs, report.done_ms, report.orders, report.total], [7, "queued", 0, null, null, null]);
  assert.ok(report.queued_ms >= before && report.queued_ms <= Date.now());
  assert.deepEqual(await t.queued(), [["ReportJob", { reportId: 4 }]]);
});

test("asking for a report of another account is not found and queues nothing; a signed-out caller gets 401", async () => {
  const t = await setup();
  const other = await t.askForReport(8, 7);
  assert.equal(other.status, 404);
  assert.equal(other.body.error, "not_found");
  const signedOut = await t.askForReport(7, null);
  assert.equal(signedOut.status, 401);
  assert.equal(signedOut.body.error, "unauthorized");
  assert.equal(await t.value("SELECT COUNT(*) FROM reports"), 3);
  assert.deepEqual(await t.queued(), []);
});

test("the report job sets the number of orders, their sum, done, done_ms and runs = 1", async () => {
  const t = await setup();
  const before = Date.now();
  await t.run(ReportJob, { reportId: 1 });
  const report = await t.db("reports").where({ id: 1 }).first();
  assert.deepEqual([report.orders, report.total, report.status, report.runs], [3, 15250, "done", 1]);
  assert.ok(report.done_ms >= before && report.done_ms <= Date.now());
});

test("the report job run a second time leaves the same numbers and runs = 2", async () => {
  const t = await setup();
  await t.run(ReportJob, { reportId: 1 });
  await t.run(ReportJob, { reportId: 1 });
  const report = await t.db("reports").where({ id: 1 }).first();
  assert.deepEqual([report.orders, report.total, report.status, report.runs], [3, 15250, "done", 2]);
});

test("a report job that fails after its update leaves the report queued with runs = 0", async () => {
  const t = await setup();
  await t.db.raw("CREATE TRIGGER report_fails AFTER UPDATE ON reports BEGIN SELECT RAISE(ABORT, 'forced by the test'); END");
  // The worker gets this error and fails the job: the library retries only what a job's `maxRetries` asks for, and the default is none.
  await assert.rejects(t.run(ReportJob, { reportId: 1 }), /forced by the test/);
  const report = await t.db("reports").where({ id: 1 }).first();
  assert.deepEqual([report.status, report.runs, report.done_ms, report.orders, report.total], ["queued", 0, null, null, null]);
});

test("a report shows as queued with nulls and as done with its numbers; another account's is not found", async () => {
  const t = await setup();
  assert.equal((await t.get("/reports/1", 7)).text, '{"id":1,"status":"queued","orders":null,"total":null}');
  assert.equal((await t.get("/reports/2", 7)).text, '{"id":2,"status":"done","orders":20,"total":15250}');
  assert.equal((await t.get("/reports/3", 7)).status, 404);
  assert.equal((await t.get("/reports/1", null)).status, 401);
});

test("the sweep marks exactly the accounts last seen before the cut-off and records one row with their number", async () => {
  const t = await setup(SWEPT);
  const before = Date.now();
  await t.run(SweepJob, {});
  assert.deepEqual(await t.db("accounts").where({ dormant: 1 }).orderBy("id").pluck("id"), [1, 4]);
  const sweeps = await t.db("sweeps").select();
  assert.equal(sweeps.length, 1);
  assert.equal(sweeps[0].marked, 2);
  assert.ok(sweeps[0].ran_ms >= before && sweeps[0].ran_ms <= Date.now());
});

test("a second sweep marks none and records a row with 0", async () => {
  const t = await setup(SWEPT);
  await t.run(SweepJob, {});
  await t.run(SweepJob, {});
  assert.deepEqual(await t.db("sweeps").orderBy("id").pluck("marked"), [2, 0]);
  assert.equal(await t.value("SELECT COUNT(*) FROM accounts WHERE dormant = 1"), 2);
});

test("a request that fails after it queued its job leaves neither the row nor the job", async () => {
  const t = await setup();
  // The job is the last thing a request writes: its insert is made to fail after the row's.
  await t.db.raw("CREATE TRIGGER queue_fails AFTER INSERT ON queue_jobs BEGIN SELECT RAISE(ABORT, 'forced by the test'); END");
  assert.equal((await t.signUp({ email: "lin@example.com", name: "Lin" })).status, 500);
  assert.equal((await t.askForReport(7, 7)).status, 500);
  assert.equal(await t.value("SELECT COUNT(*) FROM accounts"), 2);
  assert.equal(await t.value("SELECT COUNT(*) FROM reports"), 3);
  assert.equal(await t.value("SELECT COUNT(*) FROM queue_jobs"), 0);
});
