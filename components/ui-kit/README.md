# ui-kit

Accessible UI primitives for a Kumi app, powered by Kumi's built-in declarative UI runtime (`/_kumi/ui.js`) and styled with dark-mode-ready CSS custom properties. Zero external dependencies, zero database tables, and strict CSP compatibility (`default-src 'self'`). The files are yours now: this folder (`components/ui-kit/`) is only the copy they were made from.

## What was added

| Script | Route | What it does |
|---|---|---|
| `ui_kit/demo` | `GET /ui-kit` | Live showcase of every primitive (modal, drawer, tabs, dropdown, toast, data table). |

Static stylesheet: `static/ui-kit.css`.

Partials under `partials/`:

- `partials/ui_modal.html`: accessible modal dialog (`role="dialog"`, `aria-modal="true"`, Escape key and backdrop click to close).
- `partials/ui_drawer.html`: slide-over drawer panel with backdrop click and Escape key close.
- `partials/ui_tabs.html`: accessible tab bar and panels with URL query-parameter sync (`data-sync-url="tab"`).
- `partials/ui_dropdown.html`: accessible dropdown menu with toggle and Escape key close.
- `partials/ui_toast.html`: dismissible status toast banner (`role="status"`, `aria-live="polite"`).
- `partials/ui_table.html`: clean responsive data table wrapper.

## After adding

1. **Link the stylesheet** in `layouts/main.html` inside `<head>`:
   ```html
   <link rel="stylesheet" href="/static/ui-kit.css">
   ```
2. **Visit `/ui-kit`** (or link to it from your layout) to inspect every primitive in light and dark mode.
3. **Include any partial** on your own pages with `{% include "ui_modal.html" with modal %}` (see below).

## Using the primitives

Declare matching `[types.*]` objects (or query rows) in a page's `spec.toml` and include the partial in `view.html`:

```html
{% include "ui_modal.html" with modal %}
{% include "ui_drawer.html" with drawer %}
{% include "ui_tabs.html" with tabs %}
{% include "ui_dropdown.html" with dropdown %}
{% include "ui_toast.html" with toast %}
{% include "ui_table.html" with rows %}
```

Because every interactive partial uses `data-state` / `data-on:*`, Kumi automatically injects `/_kumi/ui.js` on pages that include them while leaving plain pages at zero bytes of JS.

## What is safe to change

- All colors, radii, spacing, and dark-mode custom properties in `static/ui-kit.css`.
- The markup, ARIA labels, and fields of any partial in `partials/`.
- Removing `ui_kit/demo` once you no longer need the showcase route.
