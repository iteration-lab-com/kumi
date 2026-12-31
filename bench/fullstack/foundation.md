# Stage 1: the foundation

Read [SPEC.md](SPEC.md) and the project's `AGENTS.md` first. The project is a bare starter: it runs, answers `GET /health`, and has nothing of Pulseboard. Build what the ten slices will stand on. Ten developers start from your branch at the same moment and will not edit your shared files, so these have to be complete.

## Build

1. **Accounts.** The table `users` (and `sessions`, if that is how the framework keeps them), with the three accounts of SPEC.md in every new database.
2. **Sign-in.**
   - `GET /login`: a centered card with the form `data-testid="login-form"` (fields `email` and `password`). It has no sidebar.
   - `POST /login`: starts the session and leads to `/`. A wrong e-mail or password shows the form again with one message for both cases in `data-testid="login-error"`.
   - `POST /logout`: ends the session and leads to `/login`.
   - Any page of the app leads a signed-out visitor to `/login`.
   - One obvious way for a slice to require a signed-in person and read their id and role.
3. **The stylesheet**: every token and class listed in SPEC.md under "Look", also those only the slices will use.
4. **The shell** around every signed-in page, as SPEC.md describes it, with all ten links in the order of its table. The other nine screens do not exist yet, so their links lead to a 404 for now. Whether the shell or the page writes the `h1` is your choice; make it plain how a page sets its title, so that `page-title` is there exactly once.
5. **A placeholder at `/`**: the title "Overview" (`data-testid="page-title"`) and one `card` that says what will come. The slice `overview` replaces it, so keep it in files of its own.
6. **Tests** for signing in, a refused sign-in, signing out, and the redirect of a signed-out visitor.

If a slice needs a place to put something (its styles, its routes), make sure a new file is enough, and that nobody has to add a line to a file that nine others would also change. When the way to do that is not obvious from the code, add a line about it to `AGENTS.md`.

Build none of the ten screens, no tables for them and no realtime helper.

## Checked in the browser

- `GET /health` answers `200`; a signed-out visit to `/` ends on `/login`.
- The login page is styled. A wrong password shows `login-error` and signs nobody in.
- Ada signs in, lands on `/`, and is still signed in after a reload; `current-user` shows her role. Ben and Claire can sign in too.
- The sidebar is 240px wide, its ten links are visible, below each other, and lead to the right addresses; `nav-overview` is the current one.
- The page has the background, text color, font and at least one `card` of SPEC.md; no button or field looks like the browser's own.
- At 390×844 nothing is wider than the window.
- After signing out, `/` leads to `/login` again.
