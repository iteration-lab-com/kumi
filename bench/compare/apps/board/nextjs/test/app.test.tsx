// The twelve tests of bench/compare/apps/board/SPEC.md, each on a fresh database with its own seed.
// Route Handlers are called with a request, as functions; the push is observed by reading the event
// stream the events handler returns. The page is an async Server Component: it is called with the
// request's headers mocked and what it returns is rendered to HTML.
import fs from "node:fs";
import path from "node:path";
import { NextRequest } from "next/server";
import { renderToStaticMarkup } from "react-dom/server";
import { expect, test, vi } from "vitest";
import { GET as boardJson } from "@/app/api/boards/[id]/route";
import { GET as events } from "@/app/boards/[id]/events/route";
import BoardPage from "@/app/boards/[id]/page";
import { POST as changeTask } from "@/app/boards/[id]/tasks/[task]/route";
import { GET as ping } from "@/app/ping/route";
import { setDatabase } from "@/lib/boards";
import { open } from "@/lib/db";

const page = vi.hoisted(() => ({ headers: new Headers() }));
vi.mock("next/headers", () => ({ headers: async () => page.headers }));

const SCHEMA = fs.readFileSync(path.join(__dirname, "..", "..", "schema.sql"), "utf8");

const TWO_BOARDS = `
INSERT INTO users (id, email, name) VALUES (7, 'ada@example.com', 'Ada'), (8, 'grace@example.com', 'Grace <Hopper>');
INSERT INTO boards (id, name, version) VALUES (1, 'Launch', 0), (2, 'Garden', 0);
INSERT INTO tasks (id, board_id, assignee_id, status, title) VALUES
  (1, 1, 7, 'todo', 'Write <the> plan'), (2, 1, 8, 'doing', 'Book a room'), (3, 1, 7, 'done', 'Pick a date'), (4, 2, 8, 'todo', 'Buy seeds');
`;

const signedIn = (actor: number | null): Record<string, string> => (actor === null ? {} : { "x-kumi-actor": `${actor}:user` });

function setup(seed = TWO_BOARDS) {
  const db = open(":memory:");
  db.exec(SCHEMA);
  db.exec(seed);
  setDatabase(db);
  const get = (url: string, actor: number | null) => new NextRequest(`http://test${url}`, { headers: signedIn(actor) });
  return {
    /** One value straight from the database, to see what a request left behind. */
    value: (sql: string) => db.prepare(sql).pluck().get(),
    board: (id: number, actor: number | null) => boardJson(get(`/boards/${id}`, actor), { params: Promise.resolve({ id: String(id) }) }),
    /** The page's HTML; rejects with the interrupt (notFound) the page stopped with. */
    async page(id: number, actor: number | null) {
      page.headers = new Headers(signedIn(actor));
      return renderToStaticMarkup(await BoardPage({ params: Promise.resolve({ id: String(id) }), searchParams: Promise.resolve({}) }));
    },
    change: (board: number, task: number, actor: number | null, body: unknown) =>
      changeTask(new NextRequest(`http://test/boards/${board}/tasks/${task}`, { method: "POST", headers: { "content-type": "application/json", ...signedIn(actor) }, body: JSON.stringify(body) }), {
        params: Promise.resolve({ id: String(board), task: String(task) }),
      }),
    /** An open page of a board: its event stream, read as text. `next()` is the next thing sent, or null when nothing comes. */
    async watch(board: number, actor = 7) {
      const res = await events(get(`/boards/${board}/events`, actor), { params: Promise.resolve({ id: String(board) }) });
      expect(res.status).toBe(200);
      expect(res.headers.get("content-type")).toBe("text/event-stream");
      const reader = res.body!.pipeThrough(new TextDecoderStream()).getReader();
      const next = () => Promise.race([reader.read().then((chunk) => chunk.value ?? null), new Promise<null>((resolve) => setTimeout(resolve, 50, null))]);
      expect(await next()).toBe(": open\n\n");
      return { next };
    },
  };
}

test("ping answers without a caller", async () => {
  const res = ping();
  expect(res.status).toBe(200);
  expect(await res.text()).toBe('{"ok":true}');
});

test("the board as JSON has the board with its version and its tasks in order of id with the assignee's name", async () => {
  const res = await setup().board(1, 7);
  expect(res.status).toBe(200);
  expect(await res.text()).toBe(
    '{"board":{"id":1,"name":"Launch","version":0},"tasks":[{"id":1,"status":"todo","title":"Write <the> plan","assignee_name":"Ada"},{"id":2,"status":"doing","title":"Book a room","assignee_name":"Grace <Hopper>"},{"id":3,"status":"done","title":"Pick a date","assignee_name":"Ada"}]}',
  );
});

test("a signed-out caller gets 401 for the JSON, the change and the push connection", async () => {
  const t = setup();
  expect((await t.board(1, null)).status).toBe(401);
  expect((await t.change(1, 1, null, { status: "done" })).status).toBe(401);
  expect((await events(new NextRequest("http://test/boards/1/events"), { params: Promise.resolve({ id: "1" }) })).status).toBe(401);
  expect(t.value("SELECT version FROM boards WHERE id = 1")).toBe(0);
  // Not here: the page signed out. unauthorized() works only inside a Next.js build (README.md, "Tests").
});

test("a board that does not exist is not found", async () => {
  const t = setup();
  const res = await t.board(9, 7);
  expect(res.status).toBe(404);
  expect((await res.json()).error).toBe("not_found");
  expect((await t.change(9, 1, 7, { status: "done" })).status).toBe(404);
  await expect(t.page(9, 7)).rejects.toMatchObject({ digest: "NEXT_HTTP_ERROR_FALLBACK;404" });
});

test("the page contains a task's title escaped and the three column headings", async () => {
  const html = await setup().page(1, 7);
  expect(html).toContain("<h1>Launch</h1>");
  expect(html).toContain('<span class="title">Write &lt;the&gt; plan</span> <span class="assignee">Ada</span>');
  expect(html).toContain("Grace &lt;Hopper&gt;");
  for (const status of ["todo", "doing", "done"]) expect(html).toContain(`<h2>${status}</h2>`);
  expect(html).not.toContain("Buy seeds");
});

test("changing the status returns the task and version 1, and the stored row and version agree", async () => {
  const t = setup();
  const res = await t.change(1, 1, 7, { status: "doing" });
  expect(res.status).toBe(200);
  expect(await res.text()).toBe('{"id":1,"status":"doing","title":"Write <the> plan","version":1}');
  expect(t.value("SELECT status FROM tasks WHERE id = 1")).toBe("doing");
  expect(t.value("SELECT version FROM boards WHERE id = 1")).toBe(1);
});

test("changing the title stores it trimmed and leaves the status alone", async () => {
  const t = setup();
  const res = await t.change(1, 2, 7, { title: "  Book the big room  " });
  expect(await res.text()).toBe('{"id":2,"status":"doing","title":"Book the big room","version":1}');
  expect(t.value("SELECT title FROM tasks WHERE id = 2")).toBe("Book the big room");
  expect(t.value("SELECT status FROM tasks WHERE id = 2")).toBe("doing");
});

test("a task of another board is not found and nothing changes", async () => {
  const t = setup();
  const res = await t.change(1, 4, 7, { status: "done" });
  expect(res.status).toBe(404);
  expect((await res.json()).error).toBe("not_found");
  expect(t.value("SELECT status FROM tasks WHERE id = 4")).toBe("todo");
  expect(t.value("SELECT SUM(version) FROM boards")).toBe(0);
});

test("an unknown status, a blank title and a body with neither field are each rejected, and the version stays", async () => {
  const t = setup();
  for (const body of [{ status: "later" }, { title: "   " }, { status: "done", title: "" }, {}]) {
    const res = await t.change(1, 1, 7, body);
    expect(res.status, JSON.stringify(body)).toBe(422);
    expect((await res.json()).error).toBe("invalid");
  }
  expect(t.value("SELECT status FROM tasks WHERE id = 1")).toBe("todo");
  expect(t.value("SELECT version FROM boards WHERE id = 1")).toBe(0);
});

test("a change is delivered to a subscriber of that board: the delivered update contains the new title", async () => {
  const t = setup();
  const watcher = await t.watch(1, 8);
  await t.change(1, 1, 7, { title: "Write the plan again" });
  expect(await watcher.next()).toBe('data: {"id":1,"status":"todo","title":"Write the plan again","version":1}\n\n');
});

test("a change is not delivered to a subscriber of another board", async () => {
  const t = setup();
  const watcher = await t.watch(2);
  expect((await t.change(1, 1, 7, { status: "done" })).status).toBe(200);
  expect(await watcher.next()).toBeNull();
});

test("a failure after the task is updated leaves the task and the version as they were and delivers nothing", async () => {
  const t = setup(`${TWO_BOARDS} CREATE TRIGGER version_fails BEFORE UPDATE ON boards BEGIN SELECT RAISE(ABORT, 'forced by the test'); END;`);
  const watcher = await t.watch(1);
  // Next.js answers an error a Route Handler throws with 500; called as a function, the handler rejects.
  await expect(t.change(1, 1, 7, { status: "done", title: "Changed" })).rejects.toThrow("forced by the test");
  expect(t.value("SELECT status || ' ' || title FROM tasks WHERE id = 1")).toBe("todo Write <the> plan");
  expect(t.value("SELECT version FROM boards WHERE id = 1")).toBe(0);
  expect(await watcher.next()).toBeNull();
});
