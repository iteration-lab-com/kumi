// The twelve tests of bench/compare/apps/board/SPEC.md, each on a fresh database with its own seed.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { test } = require("node:test");
const request = require("supertest");
const { createApp } = require("../src/app");
const { open } = require("../src/db");

const SCHEMA = fs.readFileSync(path.join(__dirname, "..", "..", "schema.sql"), "utf8");

const TWO_BOARDS = `
INSERT INTO users (id, email, name) VALUES (7, 'ada@example.com', 'Ada'), (8, 'grace@example.com', 'Grace');
INSERT INTO boards (id, name, version) VALUES (1, 'Launch', 0), (2, 'Hiring', 0);
INSERT INTO tasks (id, board_id, assignee_id, status, title) VALUES
  (1, 1, 7, 'todo', 'Write <the> plan'), (2, 1, 8, 'doing', 'Book a room'), (3, 1, 7, 'done', 'Pick a date'), (4, 2, 8, 'todo', 'Post the ad');
`;

function setup(seed = TWO_BOARDS) {
  const db = open(":memory:");
  db.exec(SCHEMA);
  db.exec(seed);
  const app = createApp(db);
  return {
    db,
    /** The task and the version of its board, straight from the database, to see what a request left behind. */
    task: (id) => db.prepare("SELECT tasks.status, tasks.title, boards.version FROM tasks JOIN boards ON boards.id = tasks.board_id WHERE tasks.id = ?").get(id),
    get(url, actor, accept = "application/json") {
      const req = request(app).get(url).set("Accept", accept);
      return actor === null ? req : req.set("x-kumi-actor", `${actor}:user`);
    },
    change(board, task, actor, body) {
      const req = request(app).post(`/boards/${board}/tasks/${task}`);
      return (actor === null ? req : req.set("x-kumi-actor", `${actor}:user`)).send(body);
    },
    /**
     * Open the event stream of a board on a listening server, as the page's EventSource does.
     * `next()` is what arrives within a moment, or null; `close()` ends the stream and the server.
     */
    async watch(board) {
      const server = app.listen(0, "127.0.0.1");
      await new Promise((listening) => server.once("listening", listening));
      const stop = new AbortController();
      const res = await fetch(`http://127.0.0.1:${server.address().port}/boards/${board}/events`, {
        headers: { Accept: "text/event-stream", "x-kumi-actor": "8:user" },
        signal: stop.signal,
      });
      assert.equal(res.status, 200);
      assert.equal(res.headers.get("content-type"), "text/event-stream");
      const reader = res.body.getReader();
      let pending;
      return {
        async next() {
          pending ??= reader.read();
          const chunk = await Promise.race([pending, new Promise((late) => setTimeout(late, 200, null))]);
          if (chunk === null) return null;
          pending = undefined;
          return new TextDecoder().decode(chunk.value);
        },
        close() {
          stop.abort();
          pending?.catch(() => {});
          server.close();
        },
      };
    },
  };
}

test("ping answers without a caller", async () => {
  const res = await setup("").get("/ping", null);
  assert.equal(res.status, 200);
  assert.equal(res.text, '{"ok":true}');
});

test("the board as JSON has its version and its tasks in order with the assignee's name", async () => {
  const res = await setup().get("/boards/1", 7);
  assert.equal(res.status, 200);
  assert.equal(
    res.text,
    '{"board":{"id":1,"name":"Launch","version":0},"tasks":[{"id":1,"status":"todo","title":"Write <the> plan","assignee_name":"Ada"},{"id":2,"status":"doing","title":"Book a room","assignee_name":"Grace"},{"id":3,"status":"done","title":"Pick a date","assignee_name":"Ada"}]}',
  );
});

test("a signed-out caller gets 401 for the page, the JSON, the change and the stream", async () => {
  const t = setup();
  assert.equal((await t.get("/boards/1", null, "text/html")).status, 401);
  assert.equal((await t.get("/boards/1", null)).status, 401);
  assert.equal((await t.get("/boards/1/events", null, "text/event-stream")).status, 401);
  const res = await t.change(1, 1, null, { status: "done" });
  assert.equal(res.status, 401);
  assert.equal(res.body.error, "unauthorized");
  assert.deepEqual(t.task(1), { status: "todo", title: "Write <the> plan", version: 0 });
});

test("a board that does not exist is not found", async () => {
  const t = setup();
  const res = await t.get("/boards/9", 7);
  assert.equal(res.status, 404);
  assert.equal(res.body.error, "not_found");
  assert.equal((await t.get("/boards/9", 7, "text/html")).status, 404);
  assert.equal((await t.get("/boards/9/events", 7, "text/event-stream")).status, 404);
  assert.equal((await t.change(9, 1, 7, { status: "done" })).status, 404);
});

test("the page escapes a title and has the three columns", async () => {
  const res = await setup().get("/boards/1", 7, "text/html");
  assert.equal(res.status, 200);
  assert.ok(res.text.includes("<h1>Launch</h1>"));
  assert.ok(res.text.includes('<li id="task-1"><span class="title">Write &lt;the&gt; plan</span> <span class="assignee">Ada</span></li>'), res.text);
  for (const column of ["todo", "doing", "done"]) assert.ok(res.text.includes(`<h2>${column}</h2>`));
  assert.ok(!res.text.includes("Post the ad"));
});

test("changing the status returns the task and version 1", async () => {
  const t = setup();
  const res = await t.change(1, 2, 7, { status: "done" });
  assert.equal(res.status, 200);
  assert.equal(res.text, '{"id":2,"status":"done","title":"Book a room","version":1}');
  assert.deepEqual(t.task(2), { status: "done", title: "Book a room", version: 1 });
});

test("changing the title stores it trimmed and leaves the status alone", async () => {
  const t = setup();
  const res = await t.change(1, 2, 7, { title: "  Book two rooms  " });
  assert.equal(res.status, 200);
  assert.equal(res.body.title, "Book two rooms");
  assert.equal(res.body.status, "doing");
  assert.deepEqual(t.task(2), { status: "doing", title: "Book two rooms", version: 1 });
});

test("a task of another board is not found and nothing changes", async () => {
  const t = setup();
  const res = await t.change(1, 4, 7, { status: "done" });
  assert.equal(res.status, 404);
  assert.equal(res.body.error, "not_found");
  assert.deepEqual(t.task(4), { status: "todo", title: "Post the ad", version: 0 });
  assert.equal(t.task(1).version, 0);
});

test("an unknown status, a blank title and an empty change are each rejected", async () => {
  const t = setup();
  for (const body of [{ status: "later" }, { title: "   " }, { status: "done", title: "" }, {}, { status: 3 }]) {
    const res = await t.change(1, 1, 7, body);
    assert.equal(res.status, 422, JSON.stringify(body));
    assert.equal(res.body.error, "invalid");
  }
  assert.deepEqual(t.task(1), { status: "todo", title: "Write <the> plan", version: 0 });
});

test("a change is delivered to a watcher of that board", async () => {
  const t = setup();
  const events = await t.watch(1);
  await t.change(1, 2, 7, { title: "Book two rooms" });
  assert.equal(await events.next(), 'data: {"id":2,"status":"doing","title":"Book two rooms","version":1}\n\n');
  events.close();
});

test("a change is not delivered to a watcher of another board", async () => {
  const t = setup();
  const events = await t.watch(2);
  assert.equal((await t.change(1, 2, 7, { title: "Book two rooms" })).status, 200);
  assert.equal(await events.next(), null);
  events.close();
});

test("a failure after the update leaves the task and the version and delivers nothing", async () => {
  const t = setup();
  t.db.exec("CREATE TRIGGER version_fails BEFORE UPDATE ON boards BEGIN SELECT RAISE(ABORT, 'forced by the test'); END");
  const events = await t.watch(1);
  const res = await t.change(1, 2, 7, { status: "done", title: "Changed" });
  assert.equal(res.status, 500);
  assert.deepEqual(t.task(2), { status: "doing", title: "Book a room", version: 0 });
  assert.equal(await events.next(), null);
  events.close();
});
