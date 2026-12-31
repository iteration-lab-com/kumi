# Slice: tasks

`GET /tasks`, table `work_tasks`. The team's task list, with search and a filter. Read [SPEC.md](../SPEC.md) first.

## The page

- Title: Tasks.
- The form `task-create-form`: `title` (required).
- A search field, `data-testid="task-search"`: finds tasks whose title contains the text, in upper or lower case. It acts while typing or on Enter.
- Three filter pills: `task-filter-all`, `task-filter-open`, `task-filter-done`. Search and filter work together.
- The tasks in a table. A row is `data-testid="task-row"` with `data-status="open"` or `"done"`: the title, the status as a badge, when it was created, and the button `data-testid="task-toggle"` that marks it done, or open again.

## Behaviour

- A new task is open and at the top of the list.
- Marking a task done is one click and lasts.
- **A blank title is refused**: the server answers the form's request with `422`, the page shows the reason in `data-testid="form-error"`, and no task is created. A title of spaces is blank.

## Checked in the browser

Ada sends the empty form: the answer has the status `422` and `form-error` says why. She creates two tasks and marks one done, which lasts through a reload. The filters show the open one, the done one, and both. A search for part of one title shows exactly that task.
