// The fourteen tests of bench/compare/apps/jobs/SPEC.md, each on a fresh in-memory database with its own rows.
// Route Handlers are called with a request, as functions. No worker runs here: a queued job is a row in
// the queue's table, and a job is run by creating it the way the worker does and calling execute().
import fs from "node:fs";
import path from "node:path";
import { QueueManager, type Job } from "@boringnode/queue";
import { KnexQueueSchemaService } from "@boringnode/queue/drivers/knex_adapter";
import type { Knex } from "knex";
import { NextRequest } from "next/server";
import nodemailer from "nodemailer";
import { afterAll, expect, test } from "vitest";
import { POST as askForReport } from "@/app/accounts/[id]/reports/route";
import { GET as ping } from "@/app/ping/route";
import { GET as showReport } from "@/app/reports/[id]/route";
import { POST as signUp } from "@/app/signups/route";
import ReportJob from "@/jobs/report-job";
import SweepJob from "@/jobs/sweep-job";
import WelcomeJob from "@/jobs/welcome-job";
import { open, setDatabase } from "@/lib/db";
import { setMailer } from "@/lib/mail";
import { queueConfig } from "@/lib/queue";

const SCHEMA = fs.readFileSync(path.join(__dirname, "..", "..", "schema.sql"), "utf8");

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

const openDatabases: Knex[] = [];
afterAll(async () => {
  await QueueManager.destroy();
  for (const db of openDatabases) await db.destroy();
});

const signedIn = (actor: number | null): Record<string, string> => (actor === null ? {} : { "x-kumi-actor": `${actor}:user` });

async function setup(rows = ROWS) {
  const db = open(":memory:");
  openDatabases.push(db);
  for (const sql of [SCHEMA, rows]) for (const statement of sql.split(";")) if (statement.trim()) await db.raw(statement);
  const schema = new KnexQueueSchemaService(db);
  await schema.createJobsTable();
  await schema.createSchedulesTable();
  // Mail is kept in memory instead of being sent: the message as it would go over the wire.
  const mailer = nodemailer.createTransport({ streamTransport: true, buffer: true, newline: "windows" });
  setDatabase(db);
  setMailer(mailer);
  await QueueManager.destroy();
  await QueueManager.init(queueConfig(db));
  return {
    db,
    mailer,
    /** One value straight from the database, to see what a request or a job left behind. */
    value: async (sql: string) => Object.values((await db.raw(sql))[0])[0],
    /** The jobs waiting in the queue, as [name, payload]. */
    queued: async () => (await db("queue_jobs").where({ status: "pending" }).select("data")).map((row) => JSON.parse(row.data)).map((job) => [job.name, job.payload]),
    signUp: (body: unknown) => signUp(new NextRequest("http://test/signups", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body) })),
    askForReport: (account: number, actor: number | null) =>
      askForReport(new NextRequest(`http://test/accounts/${account}/reports`, { method: "POST", headers: signedIn(actor) }), { params: Promise.resolve({ id: String(account) }) }),
    report: (id: number, actor: number | null) => showReport(new NextRequest(`http://test/reports/${id}`, { headers: signedIn(actor) }), { params: Promise.resolve({ id: String(id) }) }),
    /** Run a job as the worker does: create it, hand it its payload, execute it. */
    async run<P>(JobClass: new () => Job<P>, payload: P) {
      const job = new JobClass();
      job.$hydrate(payload, { jobId: "test", attempt: 1, queue: "default" } as Parameters<Job<P>["$hydrate"]>[1]);
      await job.execute();
    },
  };
}

test("ping answers without a caller", async () => {
  const res = ping();
  expect(res.status).toBe(200);
  expect(await res.text()).toBe('{"ok":true}');
});

test("a sign-up stores the account trimmed and in lower case, not yet welcomed, and queues one welcome job without running it", async () => {
  const t = await setup();
  const before = Date.now();
  const res = await t.signUp({ email: "  Lin@Example.COM ", name: "  Lin Clark  " });
  expect(res.status).toBe(200);
  expect(await res.text()).toBe('{"id":9}');
  const account = await t.db("accounts").where({ id: 9 }).first();
  expect([account.email, account.name, account.welcomed, account.dormant]).toEqual(["lin@example.com", "Lin Clark", 0, 0]);
  expect(account.created_ms).toBe(account.last_seen_ms);
  expect(account.created_ms >= before && account.created_ms <= Date.now()).toBe(true);
  expect(await t.queued()).toEqual([["WelcomeJob", { accountId: 9 }]]);
});

test("a sign-up with an email that is taken is 409, stores nothing and queues nothing", async () => {
  const t = await setup();
  const res = await t.signUp({ email: " ADA@example.com", name: "Another Ada" });
  expect(res.status).toBe(409);
  expect((await res.json()).error).toBe("taken");
  expect(await t.value("SELECT COUNT(*) FROM accounts")).toBe(2);
  expect(await t.queued()).toEqual([]);
});

test("a missing name, an email without @ and a name of 101 characters are each rejected, and nothing is queued", async () => {
  const t = await setup();
  for (const body of [{ email: "lin@example.com" }, { email: "lin.example.com", name: "Lin" }, { email: "lin@example.com", name: "x".repeat(101) }]) {
    const res = await t.signUp(body);
    expect(res.status, JSON.stringify(body)).toBe(422);
    expect((await res.json()).error).toBe("invalid");
  }
  expect(await t.value("SELECT COUNT(*) FROM accounts")).toBe(2);
  expect(await t.queued()).toEqual([]);
});

test("the welcome job sends one mail with the sender, recipient, subject, header and text of the specification, and sets welcomed", async () => {
  const t = await setup();
  const sent: { envelope: unknown; message: unknown }[] = [];
  const send = t.mailer.sendMail.bind(t.mailer);
  t.mailer.sendMail = (async (message: Parameters<typeof send>[0]) => sent.push(await send(message))) as unknown as typeof t.mailer.sendMail;
  await t.run(WelcomeJob, { accountId: 7 });
  expect(sent).toHaveLength(1);
  expect(sent[0].envelope).toEqual({ from: "welcome@example.com", to: ["ada@example.com"] });
  const [head, text] = String(sent[0].message).split("\r\n\r\n");
  for (const line of ["From: welcome@example.com", "To: ada@example.com", "Subject: Welcome, Ada", "X-Account: 7"]) expect(head.split("\r\n"), head).toContain(line);
  expect(text.trim()).toBe("Hello Ada, your account 7 is ready.");
  expect(await t.value("SELECT welcomed FROM accounts WHERE id = 7")).toBe(1);
});

test("asking for a report stores it queued with runs = 0 and queues one report job", async () => {
  const t = await setup();
  const before = Date.now();
  const res = await t.askForReport(7, 7);
  expect(res.status).toBe(200);
  expect(await res.text()).toBe('{"id":4}');
  const report = await t.db("reports").where({ id: 4 }).first();
  expect([report.account_id, report.status, report.runs, report.done_ms, report.orders, report.total]).toEqual([7, "queued", 0, null, null, null]);
  expect(report.queued_ms >= before && report.queued_ms <= Date.now()).toBe(true);
  expect(await t.queued()).toEqual([["ReportJob", { reportId: 4 }]]);
});

test("asking for a report of another account is not found and queues nothing; a signed-out caller gets 401", async () => {
  const t = await setup();
  const other = await t.askForReport(8, 7);
  expect(other.status).toBe(404);
  expect((await other.json()).error).toBe("not_found");
  const signedOut = await t.askForReport(7, null);
  expect(signedOut.status).toBe(401);
  expect((await signedOut.json()).error).toBe("unauthorized");
  expect(await t.value("SELECT COUNT(*) FROM reports")).toBe(3);
  expect(await t.queued()).toEqual([]);
});

test("the report job sets the number of orders, their sum, done, done_ms and runs = 1", async () => {
  const t = await setup();
  const before = Date.now();
  await t.run(ReportJob, { reportId: 1 });
  const report = await t.db("reports").where({ id: 1 }).first();
  expect([report.orders, report.total, report.status, report.runs]).toEqual([3, 15250, "done", 1]);
  expect(report.done_ms >= before && report.done_ms <= Date.now()).toBe(true);
});

test("the report job run a second time leaves the same numbers and runs = 2", async () => {
  const t = await setup();
  await t.run(ReportJob, { reportId: 1 });
  await t.run(ReportJob, { reportId: 1 });
  const report = await t.db("reports").where({ id: 1 }).first();
  expect([report.orders, report.total, report.status, report.runs]).toEqual([3, 15250, "done", 2]);
});

test("a report job that fails after its update leaves the report queued with runs = 0", async () => {
  const t = await setup();
  await t.db.raw("CREATE TRIGGER report_fails AFTER UPDATE ON reports BEGIN SELECT RAISE(ABORT, 'forced by the test'); END");
  // The worker gets this error and fails the job: the library retries only what a job's `maxRetries` asks for, and the default is none.
  await expect(t.run(ReportJob, { reportId: 1 })).rejects.toThrow(/forced by the test/);
  const report = await t.db("reports").where({ id: 1 }).first();
  expect([report.status, report.runs, report.done_ms, report.orders, report.total]).toEqual(["queued", 0, null, null, null]);
});

test("a report shows as queued with nulls and as done with its numbers; another account's is not found", async () => {
  const t = await setup();
  expect(await (await t.report(1, 7)).text()).toBe('{"id":1,"status":"queued","orders":null,"total":null}');
  expect(await (await t.report(2, 7)).text()).toBe('{"id":2,"status":"done","orders":20,"total":15250}');
  expect((await t.report(3, 7)).status).toBe(404);
  expect((await t.report(1, null)).status).toBe(401);
});

test("the sweep marks exactly the accounts last seen before the cut-off and records one row with their number", async () => {
  const t = await setup(SWEPT);
  const before = Date.now();
  await t.run(SweepJob, {});
  expect(await t.db("accounts").where({ dormant: 1 }).orderBy("id").pluck("id")).toEqual([1, 4]);
  const sweeps = await t.db("sweeps").select();
  expect(sweeps).toHaveLength(1);
  expect(sweeps[0].marked).toBe(2);
  expect(sweeps[0].ran_ms >= before && sweeps[0].ran_ms <= Date.now()).toBe(true);
});

test("a second sweep marks none and records a row with 0", async () => {
  const t = await setup(SWEPT);
  await t.run(SweepJob, {});
  await t.run(SweepJob, {});
  expect(await t.db("sweeps").orderBy("id").pluck("marked")).toEqual([2, 0]);
  expect(await t.value("SELECT COUNT(*) FROM accounts WHERE dormant = 1")).toBe(2);
});

test("a request that fails after it queued its job leaves neither the row nor the job", async () => {
  const t = await setup();
  // The job is the last thing a request writes: its insert is made to fail after the row's.
  await t.db.raw("CREATE TRIGGER queue_fails AFTER INSERT ON queue_jobs BEGIN SELECT RAISE(ABORT, 'forced by the test'); END");
  // Next.js answers an error a Route Handler throws with 500; called as a function, the handler rejects.
  await expect(t.signUp({ email: "lin@example.com", name: "Lin" })).rejects.toThrow(/forced by the test/);
  await expect(t.askForReport(7, 7)).rejects.toThrow(/forced by the test/);
  expect(await t.value("SELECT COUNT(*) FROM accounts")).toBe(2);
  expect(await t.value("SELECT COUNT(*) FROM reports")).toBe(3);
  expect(await t.value("SELECT COUNT(*) FROM queue_jobs")).toBe(0);
});
