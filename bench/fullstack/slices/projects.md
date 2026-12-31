# Slice: projects

`GET /projects`, table `projects`. The team's projects as cards. Read [SPEC.md](../SPEC.md) first.

## The page

- Title: Projects.
- The form `project-create-form`: `name` (required), `color` (an `<input type="color">`, stored as `#rrggbb`), `progress` (a whole number from 0 to 100).
- The projects in a grid. A card is `data-testid="project-card"` with `data-archived="false"` or `"true"`:
  - the name;
  - `project-color`: a badge or dot whose `background-color` is the project's color;
  - `project-progress`: the progress bar of SPEC.md, with `aria-valuenow`;
  - the button `project-archive`, which archives the project, or brings it back.

## Behaviour

- Archived projects stay on the page, after the others and visibly quieter, with the word "Archived". They can be brought back with the same button.
- A blank name, a color that is not `#rrggbb` and a progress outside 0 to 100 are refused as SPEC.md says.

## Checked in the browser

Ada creates two projects. The card of the second has its color, and a bar filled to 60 %. She archives it, which lasts through a reload, and brings it back, which lasts too.
