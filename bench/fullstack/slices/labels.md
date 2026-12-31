# Slice: labels

`GET /labels`, table `labels`. The words the team sorts its work with, each in a color. Read [SPEC.md](../SPEC.md) first.

## The page

- Title: Labels.
- The form `label-create-form`: `name` (required, up to 40 characters), `color` (an `<input type="color">`, stored as `#rrggbb`).
- The labels, each `data-testid="label-item"`:
  - `label-chip`: the name on a rounded chip whose `background-color` is the label's color. The text on it is dark or light, whichever can be read on that color;
  - the color as text;
  - the button `label-delete`. It deletes at once.

## Behaviour

- A name can be used once, in upper or lower case. A second label of that name is refused as SPEC.md says, and so are a blank name and a color that is not `#rrggbb`.

## Checked in the browser

Ada creates three labels, each with a chip in its color. They are there after a reload. She deletes one: it is gone, also after a reload, and the others are not.
