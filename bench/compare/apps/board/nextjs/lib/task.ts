// What the server and the page's script both know about a task. Nothing here touches the database.
export const STATUSES = ["todo", "doing", "done"] as const;
export type Status = (typeof STATUSES)[number];
export type Task = { id: number; status: Status; title: string; assignee_name: string };
