import { open, type Db } from "./db";
import type { Status, Task } from "./task";

export type Board = { id: number; name: string; version: number };
export type Change = { status?: Status; title?: string };

/** The board queries on one database: statements prepared once, reused for every request. */
function boardsOn(db: Db) {
  const findBoard = db.prepare<[string], Board>("SELECT id, name, version FROM boards WHERE id = ?");
  const findTasks = db.prepare<[number], Task>(
    `SELECT tasks.id, tasks.status, tasks.title, users.name AS assignee_name
     FROM tasks JOIN users ON users.id = tasks.assignee_id
     WHERE tasks.board_id = ? ORDER BY tasks.id`,
  );
  const findTask = db.prepare<[number, number], { status: Status; title: string }>("SELECT status, title FROM tasks WHERE id = ? AND board_id = ?");
  const updateTask = db.prepare<[string, string, number]>("UPDATE tasks SET status = ?, title = ? WHERE id = ?");
  const nextVersion = db.prepare<[number], { version: number }>("UPDATE boards SET version = version + 1 WHERE id = ? RETURNING version");
  const changeTask = db.transaction((board: number, id: number, change: Change) => {
    const task = findTask.get(id, board);
    if (!task) return null;
    const status = change.status ?? task.status;
    const title = change.title ?? task.title;
    updateTask.run(status, title, id);
    const { version } = nextVersion.get(board)!;
    return { id, status, title, version };
  });

  return {
    /** The board with its tasks in order of id, or null. */
    find(id: string) {
      if (!/^\d+$/.test(id)) return null;
      const board = findBoard.get(id);
      return board ? { board, tasks: findTasks.all(board.id) } : null;
    },
    exists: (id: string) => /^\d+$/.test(id) && findBoard.get(id) !== undefined,
    /** In one transaction: find the task on its board, update it, add 1 to the board's version. */
    changeTask: (board: number, id: number, change: Change) => changeTask.immediate(board, id, change),
  };
}

let current: ReturnType<typeof boardsOn> | undefined;

/** The queries on the app's database (`DB`), opened at the first request that needs it. */
export function boards() {
  return (current ??= boardsOn(open(process.env.DB ?? "board.db")));
}

/** Point the app at another database: the tests give every test its own. */
export function setDatabase(db: Db) {
  current = boardsOn(db);
}
