// What the page of a board runs: it follows the board's event stream and moves and renames tasks as they change.
(() => {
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
})();
