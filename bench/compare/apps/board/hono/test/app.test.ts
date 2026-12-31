// The twelve tests of bench/compare/apps/board/SPEC.md, each on a fresh database with its own seed.
import { Database } from "bun:sqlite";
import { expect, test } from "bun:test";
import { createApp } from "../src/app";
import { open } from "../src/db";

const SCHEMA = await Bun.file(new URL("../../schema.sql", import.meta.url)).text();

const TWO_BOARDS = `
INSERT INTO users (id, email, name) VALUES (7, 'ada@example.com', 'Ada'), (8, 'grace@example.com', 'Grace');
INSERT INTO boards (id, name, version) VALUES (1, 'Launch', 0), (2, 'Hiring', 0);
INSERT INTO tasks (id, board_id, assignee_id, status, title) VALUES
  (1, 1, 7, 'todo', 'Write <the> plan'), (2, 1, 8, 'doing', 'Book a room'), (3, 1, 7, 'done', 'Pick a date'), (4, 2, 8, 'todo', 'Post the ad');
`;

const JSON_TYPE = "application/json";

function setup(seed = TWO_BOARDS) {
  const db: Database = open(":memory:");
  db.run(SCHEMA);
  if (seed) db.run(seed);
  const app = createApp(db);
  const headers = (actor: number | null, more: Record<string, string>) => ({ ...more, ...(actor === null ? {} : { "x-kumi-actor": `${actor}:user` }) });
  return {
    db,
    /** The task and the version of its board, straight from the database, to see what a request left behind. */
    task: (id: number) =>
      db.query("SELECT tasks.status, tasks.title, boards.version FROM tasks JOIN boards ON boards.id = tasks.board_id WHERE tasks.id = ?1").get(id) as {
        status: string;
        title: string;
        version: number;
      },
    get: (path: string, actor: number | null, accept = JSON_TYPE) => app.request(path, { headers: headers(actor, { Accept: accept }) }),
    change: (board: number, task: number, actor: number | null, body: unknown) =>
      app.request(`/boards/${board}/tasks/${task}`, { method: "POST", headers: headers(actor, { "Content-Type": JSON_TYPE }), body: JSON.stringify(body) }),
    /** Open the event stream of a board, as the page's EventSource does. `next()` is what arrives within a moment, or null. */
    async watch(board: number) {
      const res = await app.request(`/boards/${board}/events`, { headers: headers(8, { Accept: "text/event-stream" }) });
      expect(res.status).toBe(200);
      expect(res.headers.get("content-type")).toBe("text/event-stream");
      const reader = res.body!.getReader();
      expect(new TextDecoder().decode((await reader.read()).value)).toBe(": open\n\n");
      const pending: { read?: ReturnType<typeof reader.read> } = {};
      return {
        async next() {
          pending.read ??= reader.read();
          const chunk = await Promise.race([pending.read, Bun.sleep(200).then(() => null)]);
          if (chunk === null) return null;
          pending.read = undefined;
          return new TextDecoder().decode(chunk.value);
        },
      };
    },
  };
}

test("ping answers without a caller", async () => {
  const res = await setup("").get("/ping", null);
  expect(res.status).toBe(200);
  expect(await res.text()).toBe('{"ok":true}');
});

test("the board as JSON has its version and its tasks in order with the assignee's name", async () => {
  const res = await setup().get("/boards/1", 7);
  expect(res.status).toBe(200);
  expect(await res.text()).toBe(
    '{"board":{"id":1,"name":"Launch","version":0},"tasks":[{"id":1,"status":"todo","title":"Write <the> plan","assignee_name":"Ada"},{"id":2,"status":"doing","title":"Book a room","assignee_name":"Grace"},{"id":3,"status":"done","title":"Pick a date","assignee_name":"Ada"}]}',
  );
});

test("a signed-out caller gets 401 for the page, the JSON, the change and the stream", async () => {
  const t = setup();
  expect((await t.get("/boards/1", null, "text/html")).status).toBe(401);
  expect((await t.get("/boards/1", null)).status).toBe(401);
  expect((await t.get("/boards/1/events", null, "text/event-stream")).status).toBe(401);
  const res = await t.change(1, 1, null, { status: "done" });
  expect(res.status).toBe(401);
  expect(await res.json()).toMatchObject({ error: "unauthorized" });
  expect(t.task(1)).toEqual({ status: "todo", title: "Write <the> plan", version: 0 });
});

test("a board that does not exist is not found", async () => {
  const t = setup();
  const res = await t.get("/boards/9", 7);
  expect(res.status).toBe(404);
  expect(await res.json()).toMatchObject({ error: "not_found" });
  expect((await t.get("/boards/9", 7, "text/html")).status).toBe(404);
  expect((await t.get("/boards/9/events", 7, "text/event-stream")).status).toBe(404);
  expect((await t.change(9, 1, 7, { status: "done" })).status).toBe(404);
});

test("the page escapes a title and has the three columns", async () => {
  const res = await setup().get("/boards/1", 7, "text/html");
  expect(res.status).toBe(200);
  const page = await res.text();
  expect(page).toContain("<h1>Launch</h1>");
  expect(page).toContain('<li id="task-1"><span class="title">Write &lt;the&gt; plan</span> <span class="assignee">Ada</span></li>');
  for (const column of ["todo", "doing", "done"]) expect(page).toContain(`<h2>${column}</h2>`);
  expect(page).not.toContain("Post the ad");
});

test("changing the status returns the task and version 1", async () => {
  const t = setup();
  const res = await t.change(1, 2, 7, { status: "done" });
  expect(res.status).toBe(200);
  expect(await res.text()).toBe('{"id":2,"status":"done","title":"Book a room","version":1}');
  expect(t.task(2)).toEqual({ status: "done", title: "Book a room", version: 1 });
});

test("changing the title stores it trimmed and leaves the status alone", async () => {
  const t = setup();
  const res = await t.change(1, 2, 7, { title: "  Book two rooms  " });
  expect(res.status).toBe(200);
  expect(await res.json()).toMatchObject({ status: "doing", title: "Book two rooms" });
  expect(t.task(2)).toEqual({ status: "doing", title: "Book two rooms", version: 1 });
});

test("a task of another board is not found and nothing changes", async () => {
  const t = setup();
  const res = await t.change(1, 4, 7, { status: "done" });
  expect(res.status).toBe(404);
  expect(await res.json()).toMatchObject({ error: "not_found" });
  expect(t.task(4)).toEqual({ status: "todo", title: "Post the ad", version: 0 });
  expect(t.task(1).version).toBe(0);
});

test("an unknown status, a blank title and an empty change are each rejected", async () => {
  const t = setup();
  for (const body of [{ status: "later" }, { title: "   " }, { status: "done", title: "" }, {}, { status: 3 }]) {
    const res = await t.change(1, 1, 7, body);
    expect(res.status).toBe(422);
    expect(await res.json()).toMatchObject({ error: "invalid" });
  }
  expect(t.task(1)).toEqual({ status: "todo", title: "Write <the> plan", version: 0 });
});

test("a change is delivered to a watcher of that board", async () => {
  const t = setup();
  const events = await t.watch(1);
  await t.change(1, 2, 7, { title: "Book two rooms" });
  expect(await events.next()).toBe('data: {"id":2,"status":"doing","title":"Book two rooms","version":1}\n\n');
});

test("a change is not delivered to a watcher of another board", async () => {
  const t = setup();
  const events = await t.watch(2);
  expect((await t.change(1, 2, 7, { title: "Book two rooms" })).status).toBe(200);
  expect(await events.next()).toBeNull();
});

test("a failure after the update leaves the task and the version and delivers nothing", async () => {
  const t = setup();
  t.db.run("CREATE TRIGGER version_fails BEFORE UPDATE ON boards BEGIN SELECT RAISE(ABORT, 'forced by the test'); END");
  const events = await t.watch(1);
  const res = await t.change(1, 2, 7, { status: "done", title: "Changed" });
  expect(res.status).toBe(500);
  expect(t.task(2)).toEqual({ status: "doing", title: "Book a room", version: 0 });
  expect(await events.next()).toBeNull();
});
