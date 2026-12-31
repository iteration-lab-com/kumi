const express = require("express");
const { requireActor } = require("./auth");
const { Hub } = require("./hub");

const STATUSES = ["todo", "doing", "done"];
const MAX_TITLE = 200; // bench-edit

const invalid = (res, message) => res.status(422).json({ error: "invalid", message });
const notFound = (res) => res.status(404).json({ error: "not_found", message: "Not found." });
const isId = (text) => /^\d+$/.test(text);

/** The routes under /boards, on the given database. */
function boards(db) {
  const router = express.Router();
  const hub = new Hub();
  router.use(requireActor);

  const findBoard = db.prepare("SELECT id, name, version FROM boards WHERE id = ?");
  const findTasks = db.prepare(
    `SELECT tasks.id, tasks.status, tasks.title, users.name AS assignee_name
     FROM tasks JOIN users ON users.id = tasks.assignee_id
     WHERE tasks.board_id = ? ORDER BY tasks.id`,
  );
  const findTask = db.prepare("SELECT status, title FROM tasks WHERE id = ? AND board_id = ?");
  const updateTask = db.prepare("UPDATE tasks SET status = ?, title = ? WHERE id = ?");
  const nextVersion = db.prepare("UPDATE boards SET version = version + 1 WHERE id = ? RETURNING version");
  const changeTask = db.transaction((board, id, change) => {
    const task = findTask.get(id, board);
    if (!task) return null;
    const status = change.status ?? task.status;
    const title = change.title ?? task.title;
    updateTask.run(status, title, id);
    const { version } = nextVersion.get(board);
    return { id, status, title, version };
  });

  router.get("/:id", (req, res) => {
    if (!isId(req.params.id)) return notFound(res);
    const board = findBoard.get(req.params.id);
    if (!board) return notFound(res);
    const tasks = findTasks.all(board.id);
    res.format({
      json: () => res.json({ board, tasks }),
      html: () => res.render("board", { board, tasks, statuses: STATUSES }),
    });
  });

  // The event stream the page opens: one event per change of a task of this board.
  router.get("/:id/events", (req, res) => {
    if (!isId(req.params.id) || !findBoard.get(req.params.id)) return notFound(res);
    res.writeHead(200, { "Content-Type": "text/event-stream", "Cache-Control": "no-cache" });
    res.flushHeaders();
    const leave = hub.join(Number(req.params.id), (change) => res.write(`data: ${change}\n\n`));
    res.on("close", leave);
  });

  router.post("/:id/tasks/:task_id", express.json(), (req, res) => {
    if (!isId(req.params.id) || !isId(req.params.task_id)) return notFound(res);
    const { status, title } = req.body ?? {};
    if (status === undefined && title === undefined) return invalid(res, "give a status, a title or both");
    if (status !== undefined && !STATUSES.includes(status)) return invalid(res, `status: must be one of ${STATUSES.join(", ")}`);
    const trimmed = typeof title === "string" ? title.trim() : "";
    if (title !== undefined && (trimmed === "" || [...trimmed].length > MAX_TITLE)) return invalid(res, `title: must be 1 to ${MAX_TITLE} characters`);
    const board = Number(req.params.id);
    const changed = changeTask.immediate(board, Number(req.params.task_id), { status, title: title === undefined ? undefined : trimmed });
    if (!changed) return notFound(res);
    // After the commit, and without waiting for anyone: every open page of this board gets the change.
    hub.publish(board, JSON.stringify(changed));
    res.json(changed);
  });

  return router;
}

module.exports = boards;
