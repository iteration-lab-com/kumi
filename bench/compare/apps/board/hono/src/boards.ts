import type { Database } from "bun:sqlite";
import type { Server } from "bun";
import { Hono } from "hono";
import { accepts } from "hono/accepts";
import { streamSSE } from "hono/streaming";
import { validator } from "hono/validator";
import { type Env, requireActor } from "./auth";
import { Hub } from "./hub";
import { boardPage } from "./views";

export const STATUSES = ["todo", "doing", "done"] as const;
const MAX_TITLE = 200; // bench-edit

export type Board = { id: number; name: string; version: number };
export type Task = { id: number; status: string; title: string; assignee_name: string };
type Change = { status?: string; title?: string };

export function boards(db: Database) {
  const app = new Hono<Env & { Bindings: Server<undefined> | undefined }>();
  const hub = new Hub();
  app.use(requireActor);

  const findBoard = db.query<Board, [number]>("SELECT id, name, version FROM boards WHERE id = ?1");
  const findTasks = db.query<Task, [number]>(
    `SELECT tasks.id, tasks.status, tasks.title, users.name AS assignee_name
     FROM tasks JOIN users ON users.id = tasks.assignee_id
     WHERE tasks.board_id = ?1 ORDER BY tasks.id`,
  );
  const findTask = db.query<{ status: string; title: string }, [number, number]>("SELECT status, title FROM tasks WHERE id = ?1 AND board_id = ?2");
  const updateTask = db.query<null, [string, string, number]>("UPDATE tasks SET status = ?1, title = ?2 WHERE id = ?3");
  const nextVersion = db.query<{ version: number }, [number]>("UPDATE boards SET version = version + 1 WHERE id = ?1 RETURNING version");
  const changeTask = db.transaction((board: number, id: number, change: Change) => {
    const task = findTask.get(id, board);
    if (!task) return null;
    const status = change.status ?? task.status;
    const title = change.title ?? task.title;
    updateTask.run(status, title, id);
    const { version } = nextVersion.get(board)!;
    return { id, status, title, version };
  });

  app.get("/:id{[0-9]+}", (c) => {
    const id = Number(c.req.param("id"));
    const board = findBoard.get(id);
    if (!board) return c.notFound();
    const tasks = findTasks.all(id);
    if (accepts(c, { header: "Accept", supports: ["application/json", "text/html"], default: "application/json" }) === "text/html") {
      return c.html(boardPage(board, tasks));
    }
    return c.json({ board, tasks });
  });

  // The event stream the page opens: one event per change of a task of this board.
  app.get("/:id{[0-9]+}/events", (c) => {
    const id = Number(c.req.param("id"));
    if (!findBoard.get(id)) return c.notFound();
    // Bun closes a connection that is silent for 10 seconds; its documentation says to lift that for an event stream.
    c.env?.timeout(c.req.raw, 0);
    return streamSSE(c, async (stream) => {
      const leave = hub.join(id, (change) => void stream.writeSSE({ data: change }));
      // Bun sends the response's headers with its first bytes: a comment line opens the stream for the browser now.
      await stream.write(": open\n\n");
      // The stream stays open until the client goes away.
      await new Promise<void>((gone) => stream.onAbort(gone));
      leave();
    });
  });

  app.post(
    "/:id{[0-9]+}/tasks/:task_id{[0-9]+}",
    validator("json", (body, c) => {
      const invalid = (message: string) => c.json({ error: "invalid", message }, 422);
      if (typeof body !== "object" || body === null) return invalid("the body must be a JSON object");
      const { status, title } = body as Record<string, unknown>;
      if (status === undefined && title === undefined) return invalid("give a status, a title or both");
      if (status !== undefined && !STATUSES.includes(status as (typeof STATUSES)[number])) return invalid(`status: must be one of ${STATUSES.join(", ")}`);
      if (title === undefined) return { status } as Change;
      const trimmed = typeof title === "string" ? title.trim() : "";
      if (trimmed === "" || [...trimmed].length > MAX_TITLE) return invalid(`title: must be 1 to ${MAX_TITLE} characters`);
      return { status, title: trimmed } as Change;
    }),
    (c) => {
      const board = Number(c.req.param("id"));
      const changed = changeTask.immediate(board, Number(c.req.param("task_id")), c.req.valid("json"));
      if (!changed) return c.notFound();
      // After the commit, and without waiting for anyone: every open page of this board gets the change.
      hub.publish(board, JSON.stringify(changed));
      return c.json(changed);
    },
  );

  return app;
}
