# Slice: settings

`GET /settings` and `GET /settings/export.csv`, table `workspace_settings`. The workspace's name and color, and a way to take them out. Read [SPEC.md](../SPEC.md) first.

## The page

- Title: Settings.
- The form `settings-form`, filled with what is stored:
  - `workspace_name` (required);
  - `accent` (one `<select>`): `sky` `#38bdf8`, `emerald` `#10b981`, `violet` `#a78bfa`, `amber` `#f59e0b`, `rose` `#fb7185`.
- `accent-swatch`: an element whose `background-color` is the stored accent.
- After saving, `data-testid="settings-saved"` says so.
- `settings-export`: a link or button that downloads the CSV with one click.

## Behaviour

- There is one row of settings. Until someone saves, it is `Pulseboard` and `sky`.
- The accent is only shown here; it does not restyle the app.
- `GET /settings/export.csv` answers a signed-in person with `text/csv` as a download (`Content-Disposition: attachment`): the line `workspace_name,accent`, then one line with the stored values. A name with a comma, a quotation mark or a line break is quoted as RFC 4180 says.
- A blank name and an accent that is not in the list are refused as SPEC.md says.

## Checked in the browser

Ada saves the name `Northwind, "Labs"` and the accent `violet`: `settings-saved` appears, and after a reload the form holds both and the swatch is violet. One click on `settings-export` downloads a file from `/settings/export.csv`, whose two lines read back as the header and those two values.
