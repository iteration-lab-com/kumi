"use client";

import { useEffect, useState } from "react";
import { STATUSES, type Task } from "@/lib/task";

type Changed = Pick<Task, "id" | "status" | "title">;

/** The three columns of a board. In the browser it follows the board's event stream and moves and renames tasks as they change. */
export function LiveBoard({ board, tasks: rendered }: { board: number; tasks: Task[] }) {
  const [tasks, setTasks] = useState(rendered);

  useEffect(() => {
    const events = new EventSource(`/boards/${board}/events`);
    // The page was rendered before the stream opened, and the browser opens a lost stream again: catch up each time.
    events.onopen = () =>
      fetch(`/boards/${board}`, { headers: { Accept: "application/json" } })
        .then((response) => response.json())
        .then((fresh: { tasks: Task[] }) => setTasks(fresh.tasks));
    events.onmessage = (event) => {
      const changed: Changed = JSON.parse(event.data);
      setTasks((now) => now.map((task) => (task.id === changed.id ? { ...task, status: changed.status, title: changed.title } : task)));
    };
    return () => events.close();
  }, [board]);

  return (
    <div className="board">
      {STATUSES.map((status) => (
        <section key={status}>
          <h2>{status}</h2>
          <ul>
            {tasks
              .filter((task) => task.status === status)
              .map((task) => (
                <li key={task.id}>
                  <span className="title">{task.title}</span> <span className="assignee">{task.assignee_name}</span>
                </li>
              ))}
          </ul>
        </section>
      ))}
    </div>
  );
}
