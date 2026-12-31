import { html, raw } from "hono/html";
import { type Board, STATUSES, type Task } from "./boards";

// What the page runs: it follows the event stream of its board and moves and renames tasks as they change.
const script = `(() => {
  const apply = (task) => {
    const item = document.getElementById("task-" + task.id);
    if (!item) return;
    item.querySelector(".title").textContent = task.title;
    const column = document.getElementById(task.status);
    if (item.parentElement === column) return;
    const next = [...column.children].find((other) => Number(other.id.slice(5)) > task.id);
    column.insertBefore(item, next ?? null);
  };
  const load = () =>
    fetch(location.pathname, { headers: { Accept: "application/json" } })
      .then((response) => response.json())
      .then((board) => board.tasks.forEach(apply));
  const events = new EventSource(location.pathname + "/events");
  // The page was rendered before the stream opened, and the browser opens a lost stream again: catch up each time.
  events.onopen = load;
  events.onmessage = (event) => apply(JSON.parse(event.data));
})();`;

const layout = (title: string, content: unknown) => html`<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>${title}</title>
<style>.board { display: flex; gap: 2rem; } .board section { flex: 1; } .assignee { color: gray; }</style>
</head>
<body>
<main>
${content}
</main>
</body>
</html>
`;

export const boardPage = (board: Board, tasks: Task[]) =>
  layout(
    board.name,
    html`<h1>${board.name}</h1>
<div class="board">
${STATUSES.map(
  (status) => html`<section>
<h2>${status}</h2>
<ul id="${status}">
${tasks
  .filter((task) => task.status === status)
  .map(
    (task) =>
      html`<li id="task-${task.id}"><span class="title">${task.title}</span> <span class="assignee">${task.assignee_name}</span></li>
`,
  )}</ul>
</section>
`,
)}</div>
<script>
${raw(script)}
</script>`,
  );
