// The fourteen tests of bench/compare/apps/jobs/SPEC.md, each on a fresh in-memory database with its own rows
// and a fresh in-memory queue. No worker runs here: a queued job is looked up in the queue, and a job is run
// by calling the function its worker calls.
import { Database } from "bun:sqlite";
import { expect, test } from "bun:test";
import { shutdownManager } from "bunqueue/client";
import nodemailer, { type Transporter } from "nodemailer";
import { createApp } from "../src/app";
import { open } from "../src/db";
import { type Queues, computeReport, queues, sendWelcome, sweep } from "../src/jobs";

const SCHEMA = await Bun.file(new URL("../../schema.sql", import.meta.url)).text();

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

const JSON_TYPE = "application/json";

function setup(rows = ROWS, broken?: (q: Queues) => Queues) {
  const db: Database = open(":memory:");
  db.run(SCHEMA);
  if (rows) db.run(rows);
  shutdownManager(); // every test starts with an empty queue engine
  const q = queues();
  const app = createApp(db, broken ? broken(q) : q);
  const headers = (actor: number | null) => ({ Accept: JSON_TYPE, "Content-Type": JSON_TYPE, ...(actor === null ? {} : { "x-kumi-actor": `${actor}:user` }) });
  return {
    db,
    /** One value straight from the database, to see what a request or a job left behind. */
    value: (sql: string) => Object.values(db.query(sql).get() as Record<string, number | string>)[0],
    /** The jobs waiting in a queue, as their payloads. */
    waiting: async (queue: "welcome" | "reports") => (await q[queue].getWaitingAsync()).map((job) => job.data as unknown),
    get: (path: string, actor: number | null) => app.request(path, { headers: headers(actor) }),
    signUp: (body: unknown) => app.request("/signups", { method: "POST", headers: headers(null), body: JSON.stringify(body) }),
    askForReport: (account: number, actor: number | null) => app.request(`/accounts/${account}/reports`, { method: "POST", headers: headers(actor) }),
  };
}

test("ping answers without a caller", async () => {
  const res = await setup("").get("/ping", null);
  expect(res.status).toBe(200);
  expect(await res.text()).toBe('{"ok":true}');
});

test("a sign-up stores the account trimmed and in lower case, not yet welcomed, and queues one welcome job without running it", async () => {
  const t = setup();
  const before = Date.now();
  const res = await t.signUp({ email: "  Lin@Example.COM ", name: "  Lin Clark  " });
  expect(res.status).toBe(200);
  expect(await res.text()).toBe('{"id":9}');
  const account = t.db.query("SELECT email, name, welcomed, dormant, created_ms, last_seen_ms FROM accounts WHERE id = 9").get() as Record<string, number | string>;
  expect([account.email, account.name, account.welcomed, account.dormant]).toEqual(["lin@example.com", "Lin Clark", 0, 0]);
  expect(account.created_ms).toBe(account.last_seen_ms);
  expect(account.created_ms as number).toBeGreaterThanOrEqual(before);
  expect(account.created_ms as number).toBeLessThanOrEqual(Date.now());
  expect(await t.waiting("welcome")).toEqual([{ accountId: 9 }]);
});

test("a sign-up with an email that is taken is 409, stores nothing and queues nothing", async () => {
  const t = setup();
  const res = await t.signUp({ email: " ADA@example.com", name: "Another Ada" });
  expect(res.status).toBe(409);
  expect(((await res.json()) as { error: string }).error).toBe("taken");
  expect(t.value("SELECT COUNT(*) FROM accounts")).toBe(2);
  expect(await t.waiting("welcome")).toEqual([]);
});

test("a missing name, an email without @ and a name of 101 characters are each rejected, and nothing is queued", async () => {
  const t = setup();
  for (const body of [{ email: "lin@example.com" }, { email: "lin.example.com", name: "Lin" }, { email: "lin@example.com", name: "x".repeat(101) }]) {
    const res = await t.signUp(body);
    expect(res.status).toBe(422);
    expect(((await res.json()) as { error: string }).error).toBe("invalid");
  }
  expect(t.value("SELECT COUNT(*) FROM accounts")).toBe(2);
  expect(await t.waiting("welcome")).toEqual([]);
});

test("the welcome job sends one mail with the sender, recipient, subject, header and text of the specification, and sets welcomed", async () => {
  const t = setup();
  // Mail is kept in memory instead of being sent: the message as it would go over the wire.
  const transport = nodemailer.createTransport({ streamTransport: true, buffer: true, newline: "windows" });
  const sent: { envelope: unknown; message: unknown }[] = [];
  const mailer = { sendMail: async (message: Parameters<typeof transport.sendMail>[0]) => sent.push(await transport.sendMail(message)) } as unknown as Transporter;
  await sendWelcome(t.db, mailer, 7);
  expect(sent.length).toBe(1);
  expect(sent[0].envelope).toEqual({ from: "welcome@example.com", to: ["ada@example.com"] });
  const [head, text] = String(sent[0].message).split("\r\n\r\n");
  for (const line of ["From: welcome@example.com", "To: ada@example.com", "Subject: Welcome, Ada", "X-Account: 7"]) expect(head.split("\r\n")).toContain(line);
  expect(text.trim()).toBe("Hello Ada, your account 7 is ready.");
  expect(t.value("SELECT welcomed FROM accounts WHERE id = 7")).toBe(1);
});

test("asking for a report stores it queued with runs = 0 and queues one report job", async () => {
  const t = setup();
  const before = Date.now();
  const res = await t.askForReport(7, 7);
  expect(res.status).toBe(200);
  expect(await res.text()).toBe('{"id":4}');
  expect(t.value("SELECT COUNT(*) FROM reports WHERE id = 4 AND account_id = 7 AND status = 'queued' AND runs = 0 AND done_ms IS NULL AND orders IS NULL AND total IS NULL")).toBe(1);
  expect(t.value("SELECT queued_ms FROM reports WHERE id = 4") as number).toBeGreaterThanOrEqual(before);
  expect(await t.waiting("reports")).toEqual([{ reportId: 4 }]);
});

test("asking for a report of another account is not found and queues nothing; a signed-out caller gets 401", async () => {
  const t = setup();
  const other = await t.askForReport(8, 7);
  expect(other.status).toBe(404);
  expect(((await other.json()) as { error: string }).error).toBe("not_found");
  const signedOut = await t.askForReport(7, null);
  expect(signedOut.status).toBe(401);
  expect(((await signedOut.json()) as { error: string }).error).toBe("unauthorized");
  expect(t.value("SELECT COUNT(*) FROM reports")).toBe(3);
  expect(await t.waiting("reports")).toEqual([]);
});

test("the report job sets the number of orders, their sum, done, done_ms and runs = 1", () => {
  const t = setup();
  const before = Date.now();
  computeReport(t.db, 1);
  expect(t.value("SELECT orders || '|' || total || '|' || status || '|' || runs FROM reports WHERE id = 1")).toBe("3|15250|done|1");
  expect(t.value("SELECT done_ms FROM reports WHERE id = 1") as number).toBeGreaterThanOrEqual(before);
});

test("the report job run a second time leaves the same numbers and runs = 2", () => {
  const t = setup();
  computeReport(t.db, 1);
  computeReport(t.db, 1);
  expect(t.value("SELECT orders || '|' || total || '|' || status || '|' || runs FROM reports WHERE id = 1")).toBe("3|15250|done|2");
});

test("a report job that fails after its update leaves the report queued with runs = 0", () => {
  const t = setup();
  t.db.run("CREATE TRIGGER report_fails AFTER UPDATE ON reports BEGIN SELECT RAISE(ABORT, 'forced by the test'); END");
  // The worker gets this error, and the queue runs the job again until its attempts are used up (3 by default).
  expect(() => computeReport(t.db, 1)).toThrow("forced by the test");
  expect(t.value("SELECT COUNT(*) FROM reports WHERE id = 1 AND status = 'queued' AND runs = 0 AND done_ms IS NULL AND orders IS NULL AND total IS NULL")).toBe(1);
});

test("a report shows as queued with nulls and as done with its numbers; another account's is not found", async () => {
  const t = setup();
  expect(await (await t.get("/reports/1", 7)).text()).toBe('{"id":1,"status":"queued","orders":null,"total":null}');
  expect(await (await t.get("/reports/2", 7)).text()).toBe('{"id":2,"status":"done","orders":20,"total":15250}');
  expect((await t.get("/reports/3", 7)).status).toBe(404);
  expect((await t.get("/reports/1", null)).status).toBe(401);
});

test("the sweep marks exactly the accounts last seen before the cut-off and records one row with their number", () => {
  const t = setup(SWEPT);
  const before = Date.now();
  expect(sweep(t.db)).toBe(2);
  expect(t.value("SELECT group_concat(id) FROM (SELECT id FROM accounts WHERE dormant = 1 ORDER BY id)")).toBe("1,4");
  expect(t.value("SELECT COUNT(*) FROM sweeps WHERE marked = 2")).toBe(1);
  expect(t.value("SELECT ran_ms FROM sweeps") as number).toBeGreaterThanOrEqual(before);
});

test("a second sweep marks none and records a row with 0", () => {
  const t = setup(SWEPT);
  sweep(t.db);
  expect(sweep(t.db)).toBe(0);
  expect(t.value("SELECT group_concat(marked) FROM (SELECT marked FROM sweeps ORDER BY id)")).toBe("2,0");
  expect(t.value("SELECT COUNT(*) FROM accounts WHERE dormant = 1")).toBe(2);
});

test("a request whose job cannot be queued has already stored its row: queueing is not part of the transaction", async () => {
  // The queue has a connection of its own, so the row is committed before the job is queued (test 14 of the SPEC,
  // for a job system that cannot promise both or neither). Queueing is made to fail to show what is left.
  const fail = { add: async () => Promise.reject(new Error("forced by the test")) };
  const t = setup(ROWS, (q) => ({ ...q, welcome: fail, reports: fail }) as unknown as Queues);
  expect((await t.signUp({ email: "lin@example.com", name: "Lin" })).status).toBe(500);
  expect((await t.askForReport(7, 7)).status).toBe(500);
  expect(t.value("SELECT COUNT(*) FROM accounts")).toBe(3); // the account is there
  expect(t.value("SELECT COUNT(*) FROM reports")).toBe(4); // and so is the report
  expect(await t.waiting("welcome")).toEqual([]); // without their jobs
  expect(await t.waiting("reports")).toEqual([]);
});
