#!/usr/bin/env node
// Proves the judge itself: node test_judge_smoke.mjs   (needs Playwright's Chromium, see judge.mjs)
//
// A small Pulseboard in plain Node, in memory, stands in for a finished app. The judge must pass all of it
// (the foundation, the ten slices, real PNG screenshots, valid JSON, exit code 0). Then the same app is
// broken in one way at a time, and the judge must fail exactly the slice that is broken, for that reason.

import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { dirname, isAbsolute, join } from "node:path";
import { fileURLToPath } from "node:url";
import { SLICES } from "./judge.mjs";

const here = dirname(fileURLToPath(import.meta.url));

// ---------------------------------------------------------------- the stand-in app

const PEOPLE = [["ada", "admin"], ["ben", "member"], ["claire", "viewer"]].map(([name, role]) => ({ email: `${name}@pulseboard.dev`, role }));
const ACCENTS = { sky: "#38bdf8", emerald: "#10b981", violet: "#a78bfa", amber: "#f59e0b", rose: "#fb7185" };
const esc = (text) => String(text).replace(/[&<>"]/g, (c) => `&#${c.charCodeAt(0)};`);

const CSS = `
*{box-sizing:border-box}
body{margin:0;background:#0b0f17;color:#e5e7eb;font:15px/1.5 Inter,system-ui,sans-serif}
.shell{display:grid;grid-template-columns:240px minmax(0,1fr);min-height:100vh}
.sidebar{border-right:1px solid #1f2937;background:#0e1420;padding:20px 12px}
.sidebar b{display:block;padding:0 12px 16px}
.sidebar a{display:block;padding:7px 12px;border-radius:8px;color:#9ca3af;text-decoration:none;text-transform:capitalize}
.sidebar a[aria-current]{background:#172033;color:#38bdf8}
main{padding:24px 28px}h1{margin:0 0 16px;font-size:22px;text-transform:capitalize}
.top{display:flex;justify-content:flex-end;gap:12px;align-items:center;color:#9ca3af}
.card{background:#131a26;border:1px solid #1f2937;border-radius:12px;padding:14px 16px;margin:0 0 12px}
.row{display:flex;gap:12px;align-items:center;flex-wrap:wrap}.columns{display:grid;grid-template-columns:repeat(3,1fr);gap:12px}
input,select,button{font:inherit;color:#e5e7eb;background:#0b0f17;border:1px solid #1f2937;border-radius:8px;padding:7px 11px}
input[type=color]{padding:2px;height:36px}
button{background:#38bdf8;border-color:#38bdf8;color:#06121c;font-weight:600;cursor:pointer}
a{color:#38bdf8}.badge{border:1px solid #1f2937;border-radius:99px;padding:1px 9px;color:#9ca3af}
.chip{border-radius:99px;padding:2px 12px;color:#06121c;font-weight:600}.error{color:#fb7185}
.bar{height:8px;width:200px;background:#1f2937;border-radius:9px}.bar i{display:block;height:100%;background:#10b981;border-radius:9px}
.login{max-width:340px;margin:18vh auto;padding:0 12px}.login input{width:100%;margin:0 0 10px}
@media(max-width:720px){.shell{display:block}.sidebar{display:flex;flex-wrap:wrap;border:0}.columns{display:block}}`;

const LIVE = `new EventSource("/events").onmessage=async()=>{const page=await(await fetch(location.href)).text();
const next=new DOMParser().parseFromString(page,"text/html").querySelector("[data-live]");document.querySelector("[data-live]").replaceWith(next)}`;

/** `broken` names the one thing that does not work ("" for none). */
function pulseboard(broken) {
  const rows = Object.fromEntries(SLICES.map((slice) => [slice, []]));
  const settings = { workspace_name: "Pulseboard", accent: "sky" };
  const sessions = new Map();
  const streams = new Set();
  let nextId = 1;

  const button = (testid, action, text) => `<form method="post" action="${action}"><button data-testid="${testid}">${text}</button></form>`;
  const form = (testid, action, fields, text) => `<form class="card row" method="post" action="${action}" data-testid="${testid}">${fields}<button>${text}</button></form>`;
  const field = (name, more = "") => `<input name="${name}" placeholder="${name.replace("_", " ")}" ${more}>`;
  const select = (name, options, chosen) => `<select name="${name}">${options.map((option) => `<option${option === chosen ? " selected" : ""}>${option}</option>`).join("")}</select>`;
  const pills = (slice, kinds) => `<p class="row">${["all", ...kinds].map((kind) => `<a class="badge" data-testid="${slice}-filter-${kind}" href="?show=${kind}">${kind}</a>`).join("")}</p>`;
  const bar = (testid, value) => `<div class="bar" role="progressbar" data-testid="${testid}" aria-valuenow="${value}"><i style="width:${value}%"></i></div>`;
  const live = (html) => `<div data-live>${html}</div>`;

  const views = {
    overview: () => live(`<div class="columns">${[["announcements", rows.overview.length], ["pinned", rows.overview.filter((row) => row.pinned).length], ["today", rows.overview.length], ["members", PEOPLE.length]]
      .map(([name, value]) => `<div class="card">${name}<h2 data-testid="kpi-${name}">${value}</h2></div>`).join("")}</div>${rows.overview.map((row) => `<div class="card" data-testid="announcement-item"><b>${esc(row.title)}</b> ${esc(row.body)}</div>`).join("")}`)
      + form("announcement-form", "/overview", `${field("title")}${field("body")}<input type="checkbox" name="pinned">`, "Post"),
    board: () => form("board-create-form", "/board", field("title"), "Add card") + live(`<div class="columns">${["todo", "doing", "done"].map((column, at, all) => {
      const cards = rows.board.filter((row) => row.column === column);
      return `<section class="card" data-testid="board-column-${column}"><p>${column} <span class="badge" data-testid="board-count-${column}">${cards.length}</span></p>${cards.map((row) =>
        `<div class="card" data-testid="board-card">${esc(row.title)}<div class="row">${[all[at - 1], all[at + 1]].filter(Boolean).map((to) => button(`card-move-${to}`, `/board/${row.id}/${to}`, to)).join("")}</div></div>`).join("")}</section>`;
    }).join("")}</div>`),
    tasks: (query, user, error) => form("task-create-form", "/tasks", `${field("title")}${error ? `<span class="error" data-testid="form-error">${error}</span>` : ""}`, "Add task")
      + `<form class="row">${field("q", `data-testid="task-search" value="${esc(query.get("q") ?? "")}"`)}</form>${pills("task", ["open", "done"])}`
      + rows.tasks.filter((row) => (query.get("show") ?? "all") === "all" || row.status === query.get("show")).filter((row) => row.title.toLowerCase().includes((query.get("q") ?? "").toLowerCase()))
        .map((row) => `<div class="card row" data-testid="task-row" data-status="${row.status}">${esc(row.title)}${button("task-toggle", `/tasks/${row.id}/toggle`, "done")}</div>`).join(""),
    projects: () => form("project-create-form", "/projects", `${field("name")}${field("color", 'type="color"')}${field("progress", 'type="number"')}`, "Create")
      + rows.projects.map((row) => `<div class="card row" data-testid="project-card" data-archived="${row.archived}"><i class="chip" data-testid="project-color" style="background:${row.color}">&nbsp;</i>${esc(row.name)}${bar("project-progress", row.progress)}${button("project-archive", `/projects/${row.id}/archive`, "archive")}</div>`).join(""),
    labels: () => form("label-create-form", "/labels", `${field("name")}${field("color", 'type="color"')}`, "Create")
      + rows.labels.map((row) => `<div class="card row" data-testid="label-item"><span class="chip" data-testid="label-chip" style="background:${row.color}">${esc(row.name)}</span>${button("label-delete", `/labels/${row.id}/delete`, "delete")}</div>`).join(""),
    team: (query, user) => (user.role === "viewer" ? '<p class="card" data-testid="team-readonly">You can look, not invite.</p>' : form("team-invite-form", "/team", `${field("email")}${select("role", ["admin", "member", "viewer"])}`, "Invite"))
      + pills("team", ["admin", "member", "viewer"]) + [...PEOPLE, ...rows.team].filter((row) => (query.get("show") ?? "all") === "all" || row.role === query.get("show"))
        .map((row) => `<div class="card row" data-testid="member-row" data-role="${row.role}">${esc(row.email)}<span class="badge" data-testid="role-badge">${row.role}</span></div>`).join(""),
    feedback: (query) => form("feedback-form", "/feedback", `${field("title")}${field("details")}`, "Send") + pills("feedback", ["open", "planned", "shipped"])
      + rows.feedback.filter((row) => (query.get("show") ?? "all") === "all" || row.status === query.get("show")).map((row) => `<div class="card row" data-testid="feedback-item" data-status="${row.status}"><b>${esc(row.title)}</b>
        <span data-testid="feedback-votes">${row.votes}</span>${button("feedback-upvote", `/feedback/${row.id}/vote`, "upvote")}${button("feedback-set-planned", `/feedback/${row.id}/planned`, "plan")}</div>`).join(""),
    milestones: () => form("milestone-create-form", "/milestones", `${field("title")}${field("due_date", 'type="date"')}${field("progress", 'type="number"')}`, "Create")
      + [...rows.milestones].sort((a, b) => a.due_date.localeCompare(b.due_date)).map((row) => `<div class="card row" data-testid="milestone-item" data-status="${row.status}">${esc(row.title)}<time data-testid="milestone-due" datetime="${row.due_date}">${row.due_date}</time>${bar("milestone-progress", row.progress)}${button("milestone-toggle", `/milestones/${row.id}/toggle`, "toggle")}</div>`).join(""),
    activity: (query) => form("activity-create-form", "/activity", `${select("kind", ["deploy", "alert", "note"])}${field("message")}`, "Log") + pills("activity", ["deploy", "alert", "note"])
      + live(rows.activity.filter((row) => (query.get("show") ?? "all") === "all" || row.kind === query.get("show")).map((row) => `<div class="card row" data-testid="activity-item" data-kind="${row.kind}"><span class="badge">${row.kind}</span>${esc(row.message)}</div>`).join("")),
    settings: (query) => form("settings-form", "/settings", `<input name="workspace_name" value="${esc(settings.workspace_name)}">${select("accent", Object.keys(ACCENTS), settings.accent)}<i class="chip" data-testid="accent-swatch" style="background:${ACCENTS[settings.accent]}">&nbsp;</i>${query.has("saved") ? '<span data-testid="settings-saved">Saved</span>' : ""}`, "Save")
      + '<p class="card"><a data-testid="settings-export" href="/settings/export.csv">Export as CSV</a></p>',
  };

  const create = {
    overview: (row) => ({ ...row, pinned: row.pinned === "on" }),
    board: (row) => ({ ...row, column: "todo" }),
    tasks: (row) => ({ ...row, status: "open" }),
    projects: (row) => ({ ...row, archived: false }),
    feedback: (row) => ({ ...row, status: "open", votes: 0 }),
    milestones: (row) => ({ ...row, status: "open" }),
  };
  const flip = (row) => (row.status = row.status === "open" ? "done" : "open");
  const act = {
    board: (row, verb) => (row.column = verb),
    tasks: flip,
    projects: (row) => (row.archived = !row.archived),
    labels: (row) => rows.labels.splice(rows.labels.indexOf(row), 1),
    feedback: (row, verb) => (verb === "vote" ? (row.votes += broken === "votes" ? 0 : 1) : (row.status = verb)),
    milestones: flip,
  };

  const page = (slice, user, html) => `<!doctype html><html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width"><title>${slice}</title>
    ${broken === "unstyled" ? "" : `<style>${CSS}</style>`}${user ? `<div class="shell"><nav class="sidebar" data-testid="sidebar"><b>Pulseboard</b>${SLICES.map((name) =>
      `<a data-testid="nav-${name}" href="${name === "overview" ? "/" : `/${name}`}"${name === slice ? ' aria-current="page"' : ""}>${name}</a>`).join("")}</nav>
    <main${broken === "overflow" ? ' style="width:1500px"' : ""}><div class="top"><span data-testid="current-user">${user.email} · ${user.role}</span>${button("logout", "/logout", "Sign out")}</div><h1 data-testid="page-title">${slice}</h1>${html}</main></div>` : html}
    ${html.includes("data-live") && broken !== "live" ? `<script>${LIVE}</script>` : ""}${user && broken === "script" ? "<script>undefinedFunction()</script>" : ""}</html>`;

  const server = createServer(async (request, response) => {
    const url = new URL(request.url, "http://app");
    const [, first = "", id, verb] = url.pathname.split("/");
    const slice = first || "overview";
    const user = sessions.get(request.headers.cookie?.match(/sid=(\w+)/)?.[1]);
    const send = (status, body, headers = {}) => response.writeHead(status, { "content-type": "text/html; charset=utf-8", ...headers }).end(body);
    const go = (to, headers) => send(303, "", { location: to, ...headers });
    const login = (error = "") => page("login", null, `<div class="login card"><h1>Sign in</h1><form method="post" data-testid="login-form">${field("email")}${field("password", 'type="password"')}${error && `<p class="error" data-testid="login-error">${error}</p>`}<button>Sign in</button></form></div>`);

    let sent = "";
    for await (const chunk of request) sent += chunk;
    const data = Object.fromEntries(new URLSearchParams(sent));

    if (slice === "health") return send(200, "ok");
    if (slice === "login") {
      if (request.method === "GET") return send(200, login());
      const person = PEOPLE.find((someone) => someone.email === data.email);
      if (!person || data.password !== "pulseboard-demo") return send(422, login("Wrong e-mail or password."));
      const sid = Math.random().toString(36).slice(2);
      sessions.set(sid, person);
      return go("/", { "set-cookie": `sid=${sid}; Path=/; HttpOnly` });
    }
    if (!user) return go("/login");
    if (slice === "logout") return go("/login", { "set-cookie": "sid=; Path=/; Max-Age=0" });
    if (slice === "events") {
      response.writeHead(200, { "content-type": "text/event-stream" }).write(": open\n\n");
      streams.add(response);
      return request.socket.on("close", () => streams.delete(response));
    }
    if (url.pathname === "/settings/export.csv") {
      return send(200, `workspace_name,accent\r\n${broken === "csv" ? settings.workspace_name : `"${settings.workspace_name.replaceAll('"', '""')}"`},${settings.accent}\r\n`, { "content-type": "text/csv", "content-disposition": 'attachment; filename="workspace.csv"' });
    }
    if (!views[slice]) return send(404, "not found");
    if (request.method === "GET") return send(200, page(slice, user, views[slice](url.searchParams, user)));

    if (slice === "team" && user.role === "viewer" && broken !== "rbac") return send(403, "forbidden");
    if (slice === "settings") Object.assign(settings, data);
    else if (id) act[slice](rows[slice].find((row) => row.id === Number(id)), verb);
    else if (data.title === "") return send(broken === "422" ? 200 : 422, page(slice, user, views[slice](url.searchParams, user, "Give it a title.")));
    else rows[slice].unshift({ id: nextId++, ...(create[slice]?.(data) ?? data) });
    for (const stream of streams) stream.write("data: changed\n\n");
    go(slice === "settings" ? "/settings?saved" : slice === "overview" ? "/" : `/${slice}`);
  });
  return new Promise((ready) => server.listen(0, "127.0.0.1", () => ready({ server, url: `http://127.0.0.1:${server.address().port}` })));
}

// ---------------------------------------------------------------- the judge, run as a command

async function run(broken, slices) {
  const folder = mkdtempSync(join(tmpdir(), "judge-smoke-"));
  const { server, url } = await pulseboard(broken);
  try {
    const args = [join(here, "judge.mjs"), "--url", url, "--slices", slices, "--screenshots", join(folder, "shots"), "--json-out", join(folder, "out", "judge.json")];
    const child = spawn(process.execPath, args, { stdio: ["ignore", "pipe", "pipe"] });
    let output = "";
    for (const stream of [child.stdout, child.stderr]) stream.on("data", (chunk) => (output += chunk));
    const code = await new Promise((done) => child.on("close", done));
    if (code !== 0 && code !== 1) throw new Error(`the judge exited with ${code}:\n${output}`);
    const report = JSON.parse(readFileSync(join(folder, "out", "judge.json"), "utf8"));
    const pictures = Object.fromEntries(Object.entries(report.slices).map(([slice, { screenshot }]) => [slice, screenshot && size(screenshot)]));
    if (slices === "all") pictures["board-live-tab2"] = size(join(folder, "shots", "board-live-tab2.png"));
    return { code, report, pictures, output };
  } finally {
    server.close();
    server.closeAllConnections();
    rmSync(folder, { recursive: true, force: true });
  }
}

/** Width and height out of a PNG's header. */
function size(file) {
  assert.ok(isAbsolute(file), `${file} should be an absolute path`);
  const bytes = readFileSync(file);
  assert.equal(bytes.subarray(1, 4).toString(), "PNG", `${file} is not a PNG`);
  return `${bytes.readUInt32BE(16)}x${bytes.readUInt32BE(20)}`;
}

const BROKEN = [
  // what is broken, the slices judged, the one that must fail, and why
  ["unstyled", "foundation", "foundation", /page background is/],
  ["unstyled", "labels", "labels", /page background is/],
  ["overflow", "projects", "projects", /wider than the window/],
  ["script", "milestones", "milestones", /undefinedFunction/],
  ["live", "board,tasks", "board", /the other tab does not show/],
  ["422", "tasks", "tasks", /should answer the form with 422/],
  ["votes", "feedback", "feedback", /feedback-votes should be 1/],
  ["rbac", "team", "team", /answered a viewer with 200/],
  ["csv", "settings", "settings", /the file holds/],
];

const began = Date.now();
const whole = await run("", "all");
assert.equal(whole.code, 0, whole.output);
assert.deepEqual(Object.keys(whole.report.slices), ["foundation", ...SLICES]);
assert.deepEqual([whole.report.passed, whole.report.total, whole.report.ok], [10, 10, true]);
assert.deepEqual([whole.report.console_errors, whole.report.page_errors, whole.report.live_sync_passed], [0, 0, true]);
assert.ok(whole.report.live_sync_ms >= 0 && whole.report.live_sync_ms < 3500);
for (const [name, picture] of Object.entries(whole.pictures)) assert.equal(picture, "1280x720", `the screenshot of ${name}`);
console.log(whole.output.trim());
console.log(`ok  the whole app passes: ${Object.keys(whole.pictures).length} screenshots of 1280x720, live sync ${whole.report.live_sync_ms} ms\n`);

const queue = [...BROKEN];
await Promise.all([1, 2, 3].map(async () => {
  for (let next; (next = queue.shift()); ) {
    const [broken, slices, slice, why] = next;
    const { code, report, pictures, output } = await run(broken, slices);
    assert.equal(code, 1, `broken "${broken}" should fail:\n${output}`);
    assert.match(report.slices[slice].error, why);
    assert.equal(pictures[slice], "1280x720");
    for (const [other, result] of Object.entries(report.slices)) assert.equal(result.ok, other !== slice, `${other}: ${result.error}`);
    console.log(`ok  broken "${broken}" fails ${slice}: ${report.slices[slice].error}`);
  }
}));
console.log(`\ntest_judge_smoke: ok · ${1 + BROKEN.length} runs of the judge in real Chromium · ${((Date.now() - began) / 1000).toFixed(1)} s`);
