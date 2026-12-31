#!/usr/bin/env node
// The Pulseboard judge: drives a running app in real headless Chromium and says which slices work.
//
//   node judge.mjs --url http://127.0.0.1:4100 --slices all --screenshots shots --json-out judge.json
//
//   --url          the running app (default http://127.0.0.1:4100)
//   --slices       all | foundation | a comma list of slice ids. `all` is the foundation and the ten slices.
//   --screenshots  folder for the PNG files (default: none are taken)
//   --json-out     file for the result (default: printed after the summary)
//
// Exit code: 0 every requested slice passed, 1 at least one failed (the JSON is written all the same),
// 2 the judge itself could not run (bad arguments, no Playwright, no Chromium).
//
// `passed` and `total` count the ten product slices, so a run of `all` is out of 10; `foundation` is
// reported next to them and counted only when it is all that was asked for. `ok` is true when
// everything requested passed, the foundation included.
//
// It knows nothing about the framework behind the URL: it uses forms, buttons and links as a person
// does, finds them by the `data-testid`s and field names of SPEC.md, and never posts to an address
// the page did not post to itself. It creates its own rows under names no earlier run used, so it can
// be run again on the same database.
//
// Playwright (written with 1.66) is looked for, in this order: $PLAYWRIGHT_PATH
// (a `playwright` package folder or the node_modules that holds one), node_modules upwards from this
// file, upwards from the current folder, ~/node_modules, and npm's global folder. When the Chromium that
// version wants is not installed, the newest one `playwright install` has left on the machine is used.

import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

export const SLICES = ["overview", "board", "tasks", "projects", "labels", "team", "feedback", "milestones", "activity", "settings"];
const pathOf = (slice) => (slice === "overview" ? "/" : `/${slice}`);

const DESKTOP = { width: 1280, height: 720 };
const MOBILE = { width: 390, height: 844 };
const PASSWORD = "pulseboard-demo";
const ADA = "ada@pulseboard.dev";
const BEN = "ben@pulseboard.dev";
const CLAIRE = "claire@pulseboard.dev";
const ROLES = { [ADA]: "admin", [BEN]: "member", [CLAIRE]: "viewer" };
const STEP_MS = 5_000; // for one thing to appear after one action
const CHECK_MS = 30_000; // for one whole check, whatever hangs in it
const LIVE_MS = 3_500; // for a change to reach another open tab
const ACCENTS = { sky: "#38bdf8", emerald: "#10b981", violet: "#a78bfa", amber: "#f59e0b", rose: "#fb7185" };

// ---------------------------------------------------------------- Playwright

/** Every `playwright` package this machine offers, best first. */
function* playwrights() {
  const seen = new Set();
  const candidates = [];
  const named = process.env.PLAYWRIGHT_PATH;
  if (named) candidates.push(resolve(named), join(resolve(named), "playwright"), join(resolve(named), "node_modules", "playwright"));
  for (const start of [dirname(fileURLToPath(import.meta.url)), process.cwd(), homedir()]) {
    for (let folder = start; ; folder = dirname(folder)) {
      candidates.push(join(folder, "node_modules", "playwright"));
      if (folder === dirname(folder)) break;
    }
  }
  try {
    candidates.push(join(execFileSync("npm", ["root", "-g"], { encoding: "utf8" }).trim(), "playwright"));
  } catch {
    // No npm: the other places are enough.
  }
  for (const folder of candidates) {
    if (seen.has(folder) || !existsSync(join(folder, "package.json"))) continue;
    seen.add(folder);
    yield folder;
  }
}

/** The Chromiums `playwright install` has put on this machine, newest first. */
function chromiums() {
  const cache = { darwin: join(homedir(), "Library", "Caches"), win32: process.env.LOCALAPPDATA ?? "" }[process.platform] ?? process.env.XDG_CACHE_HOME ?? join(homedir(), ".cache");
  const root = process.env.PLAYWRIGHT_BROWSERS_PATH || join(cache, "ms-playwright");
  if (!existsSync(root)) return [];
  return readdirSync(root)
    .filter((name) => /^chromium_headless_shell-\d+$/.test(name))
    .sort((a, b) => Number(b.split("-")[1]) - Number(a.split("-")[1]))
    .flatMap((name) => readdirSync(join(root, name)).map((build) => join(root, name, build, "chrome-headless-shell")))
    .filter((file) => existsSync(file));
}

/**
 * Launch Chromium: with the first Playwright whose own browser is installed, else with the newest
 * Chromium another version of Playwright has installed (they differ by a few weeks of Chromium).
 */
async function launch() {
  const packages = [...playwrights()];
  const tried = [];
  for (const executablePath of [undefined, ...chromiums()]) {
    for (const folder of packages) {
      try {
        const { chromium } = createRequire(join(folder, "package.json"))(folder);
        return await chromium.launch({ headless: true, executablePath });
      } catch (error) {
        tried.push(`  ${folder}: ${firstLine(error)}`);
      }
    }
  }
  throw new Error(
    `no Playwright with a working Chromium was found.\n${tried.join("\n")}\n` +
      "fix: npm install playwright && npx playwright install chromium, or set PLAYWRIGHT_PATH to a playwright package folder",
  );
}

// ---------------------------------------------------------------- small helpers

const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
const plain = (text) => String(text).replace(/\u001b\[[0-9;]*m/g, "");
const firstLine = (error) => plain(error?.message ?? error).split("\n")[0].slice(0, 400);
const rgb = (hex) => `rgb(${[1, 3, 5].map((at) => parseInt(hex.slice(at, at + 2), 16)).join(", ")})`;

/** Ask `probe` until it answers something true; fail with `what` and its last answer. */
async function until(probe, what, ms = STEP_MS) {
  const end = Date.now() + ms;
  let last;
  for (;;) {
    try {
      last = await probe();
      if (last) return last;
    } catch (error) {
      last = firstLine(error);
    }
    if (Date.now() > end) throw new Error(`${what} (waited ${ms} ms${last ? `; last: ${last}` : ""})`);
    await sleep(40);
  }
}

/** The one whole number an element shows. */
async function number(locator, name) {
  const text = await locator.first().innerText({ timeout: STEP_MS });
  const found = text.match(/\d+/g) ?? [];
  if (found.length !== 1) throw new Error(`${name} should show one whole number, it shows ${JSON.stringify(text)}`);
  return Number(found[0]);
}

/** RFC 4180, as much as an export needs: quoted cells, doubled quotes, CRLF or LF. */
export function parseCsv(text) {
  const rows = [[]];
  let cell = "";
  let quoted = false;
  const source = text.replace(/^\ufeff/, "");
  for (let i = 0; i < source.length; i++) {
    const c = source[i];
    if (quoted) {
      if (c !== '"') cell += c;
      else if (source[i + 1] === '"') cell += source[++i];
      else quoted = false;
    } else if (c === '"') quoted = true;
    else if (c === ",") {
      rows.at(-1).push(cell);
      cell = "";
    } else if (c === "\n") {
      rows.at(-1).push(cell.replace(/\r$/, ""));
      cell = "";
      rows.push([]);
    } else cell += c;
  }
  rows.at(-1).push(cell);
  return rows.filter((row) => row.length > 1 || row[0] !== "");
}

// ---------------------------------------------------------------- a page and what is said on its console

/** What went wrong in the pages of one slice, without what the judge itself provoked. */
class Watch {
  constructor(requested) {
    this.consoleErrors = [];
    this.pageErrors = [];
    this.allowed = new Set(); // HTTP statuses a check provokes on purpose
    this.leaving = 0; // the judge is loading another page: requests it cuts off are not the app's fault
    // A sidebar may prefetch what it links to; the screens of slices nobody asked for need not exist yet.
    this.absent = new Set(SLICES.filter((slice) => slice !== "overview" && !requested.includes(slice)).map(pathOf));
  }

  attach(page) {
    page.on("pageerror", (error) => this.pageErrors.push(firstLine(error)));
    page.on("console", (message) => {
      if (message.type() !== "error") return;
      const text = message.text();
      const address = message.location()?.url ?? "";
      const status = Number(text.match(/status of (\d{3})/)?.[1]);
      const path = URL.canParse(address) ? new URL(address).pathname : "";
      if (status && this.allowed.has(status)) return;
      if (status === 404 && (path === "/favicon.ico" || this.absent.has(path))) return;
      if (this.leaving && /Failed to fetch|NetworkError|AbortError|ERR_ABORTED|ERR_NETWORK_CHANGED/.test(text)) return;
      this.consoleErrors.push(plain(path ? `${text} (${path})` : text).slice(0, 400));
    });
  }
}

/** One browser tab, with the few things the checks do in it. */
class Tab {
  constructor(page, base, watch) {
    Object.assign(this, { page, base, watch, writes: new Set(), sent: [] });
    watch.attach(page);
    page.on("dialog", (dialog) => dialog.accept().catch(() => {}));
    page.on("request", (request) => {
      if (request.method() === "GET" || new URL(request.url()).origin !== new URL(base).origin) return;
      this.writes.add(request);
      this.sent.push(request);
    });
    const done = (request) => this.writes.delete(request);
    page.on("requestfinished", done);
    page.on("requestfailed", done);
  }

  get = (testid) => this.page.getByTestId(testid);

  /** The element with this testid that contains this text. */
  row = (testid, text) => this.get(testid).filter({ hasText: text });

  async load(go) {
    await this.settled();
    this.watch.leaving++;
    try {
      const response = await go();
      await this.ready();
      return response;
    } finally {
      this.watch.leaving--;
    }
  }

  open = (path) => this.load(() => this.page.goto(this.base + path, { waitUntil: "load" }));
  reload = () => this.load(() => this.page.reload({ waitUntil: "load" }));

  /** A page of React is on the screen before its buttons work: wait for that, then a moment for any script. */
  async ready() {
    const hydrated = () => !("__next_f" in window) || [...document.body.querySelectorAll("*")].some((element) => Object.keys(element).some((key) => key.startsWith("__react")));
    await until(() => this.page.evaluate(hydrated), "the page did not hydrate").catch(() => {});
    await sleep(120);
  }

  /** No write is on its way: a reload would cut it off. */
  async settled() {
    const end = Date.now() + STEP_MS;
    while (this.writes.size && Date.now() < end) await sleep(20);
  }

  async fill(form, values) {
    for (const [name, value] of Object.entries(values)) {
      const field = form.locator(`[name="${name}"]:not([type="hidden"])`).first();
      const kind = await field.evaluate((element) => (element.tagName === "SELECT" ? "select" : element.type), null, { timeout: STEP_MS });
      if (kind === "select") await field.selectOption(value);
      else if (kind === "checkbox") await field.setChecked(value);
      else if (kind === "radio") await form.locator(`[name="${name}"][value="${value}"]`).check();
      else await field.fill(String(value));
    }
  }

  /** Fill in a form and send it. Its own `required` attributes are turned off: the server's answer counts. */
  async submit(testid, values) {
    const form = this.get(testid);
    await form.waitFor({ state: "visible" });
    await this.fill(form, values);
    await form.evaluate((element) => {
      const real = element.matches("form") ? element : element.querySelector("form");
      if (real) real.noValidate = true;
    });
    await form.locator('button:not([type="button"]):not([type="reset"]), input[type="submit"]').first().click();
  }

  /** Create something through a form and wait for its row. */
  async create(testid, values, rowid, text) {
    await this.submit(testid, values);
    const row = this.row(rowid, text);
    await until(() => row.count(), `after ${testid} was sent, no ${rowid} contains "${text}"`);
    return row.first();
  }

  signIn = async (email, password = PASSWORD) => {
    await this.open("/login");
    await this.submit("login-form", { email, password });
  };
}

/** What is wrong with the look of the page, read from computed styles and boxes. */
function lookOf({ shell, slices }) {
  const problems = [];
  const style = (element) => getComputedStyle(element);
  const shown = (element) => element.getClientRects().length > 0 && style(element).visibility !== "hidden";
  const body = style(document.body);
  const clear = "rgba(0, 0, 0, 0)";
  const background = body.backgroundColor === clear ? style(document.documentElement).backgroundColor : body.backgroundColor;
  if (background !== "rgb(11, 15, 23)") problems.push(`the page background is ${background}, not #0b0f17`);
  if (body.color !== "rgb(229, 231, 235)") problems.push(`the text colour of body is ${body.color}, not #e5e7eb`);
  if (!/inter|system-ui|sans/i.test(body.fontFamily)) problems.push(`the font is ${body.fontFamily}`);

  const cards = [...document.querySelectorAll(".card")].filter(shown);
  if (!cards.length) problems.push("there is no visible .card");
  else if (!cards.some((card) => style(card).backgroundColor === "rgb(19, 26, 38)")) problems.push(`.card is ${style(cards[0]).backgroundColor}, not #131a26`);
  else if (!cards.some((card) => parseFloat(style(card).borderTopWidth) > 0 && parseFloat(style(card).borderTopLeftRadius) > 0)) problems.push(".card has no border or no rounded corners");

  for (const control of [...document.querySelectorAll("button, input, select, textarea")].filter(shown)) {
    if (["checkbox", "radio", "color", "range", "file"].includes(control.type)) continue;
    const color = style(control).backgroundColor;
    if (["rgb(239, 239, 239)", "rgb(255, 255, 255)"].includes(color)) {
      problems.push(`a <${control.tagName.toLowerCase()}> has the browser's own look (${color})`);
      break;
    }
  }

  if (shell) {
    const sidebar = document.querySelector('[data-testid="sidebar"]');
    const box = sidebar?.getBoundingClientRect();
    if (!sidebar || !shown(sidebar)) problems.push("there is no visible sidebar");
    else if (Math.abs(box.width - 240) > 8 || box.left > 1) problems.push(`the sidebar is ${Math.round(box.width)} px wide at x=${Math.round(box.left)}, not 240 px at the left edge`);
    let below = -1;
    for (const slice of slices) {
      const link = document.querySelector(`[data-testid="nav-${slice}"]`);
      if (!link || !shown(link)) {
        problems.push(`nav-${slice} is not visible`);
        continue;
      }
      const { top, bottom, right } = link.getBoundingClientRect();
      if (top < below - 1) problems.push(`nav-${slice} is not below the link before it`);
      if (box && right > box.right + 1) problems.push(`nav-${slice} sticks out of the sidebar`);
      if (["rgb(0, 0, 238)", "rgb(85, 26, 139)"].includes(style(link).color)) problems.push(`nav-${slice} has the browser's own link colour`);
      below = bottom;
    }
    const title = document.querySelector('[data-testid="page-title"]');
    if (!title || !shown(title)) problems.push("there is no visible page-title");
    else if (box && title.getBoundingClientRect().left < box.right) problems.push("the page title lies under the sidebar");
  }

  const wide = document.documentElement.scrollWidth - window.innerWidth;
  if (wide > 1) problems.push(`the page is ${wide} px wider than the window`);
  return problems;
}

async function assertLook(tab, shell = true) {
  const problems = await tab.page.evaluate(lookOf, { shell, slices: SLICES });
  if (problems.length) throw new Error(problems.slice(0, 4).join("; "));
}

async function assertFits(tab, where) {
  const wide = await tab.page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
  if (wide > 1) throw new Error(`${where} is ${wide} px wider than a ${MOBILE.width} px window`);
}

/** The shell says which role the signed-in person has. */
async function assertUser(tab, email) {
  const shown = await tab.get("current-user").first().innerText({ timeout: STEP_MS });
  if (!shown.toLowerCase().includes(ROLES[email])) throw new Error(`for ${email}, current-user should contain "${ROLES[email]}"; it shows ${JSON.stringify(shown)}`);
}

const attribute = (locator, name) => locator.first().getAttribute(name, { timeout: STEP_MS });
const assertColor = async (locator, hex, name) => {
  await until(async () => {
    const color = await locator.first().evaluate((element) => getComputedStyle(element).backgroundColor, null, { timeout: 1_000 });
    return color === rgb(hex) || Promise.reject(new Error(color));
  }, `${name} should have the background ${hex}`);
};

/** Wait for this row to have data-<name>="<value>". */
const hasData = (row, name, value) => until(async () => {
  const now = await row.first().getAttribute(`data-${name}`, { timeout: 1_000 });
  return now === value || Promise.reject(new Error(`data-${name}="${now}"`));
}, `the row should get data-${name}="${value}"`);

const gone = (locator, what) => until(async () => (await locator.count()) === 0, what);
const there = (locator, what) => until(() => locator.count(), what);

/**
 * Do `act` in one tab and wait until `selector` with `text` is in another one that nobody touches.
 * Answers the milliseconds from the click to the change, both read from the browser's own clock.
 */
async function reaches(from, to, selector, text, act) {
  await to.page.evaluate(({ selector, text }) => {
    window.__judge = { seen: 0 };
    const look = () => {
      if (window.__judge.seen) return;
      if ([...document.querySelectorAll(selector)].some((element) => element.textContent.includes(text))) window.__judge.seen = Date.now();
    };
    new MutationObserver(look).observe(document, { childList: true, subtree: true, characterData: true, attributes: true });
    look();
  }, { selector, text });
  if (await to.page.evaluate(() => window.__judge.seen)) throw new Error(`"${text}" is in the other tab before the change was made`);
  const began = Date.now();
  from.clicked = 0;
  await act();
  const seen = await until(() => to.page.evaluate(() => {
    if (!window.__judge) throw new Error("the other tab was reloaded; it has to change in place");
    return window.__judge.seen;
  }), `the other tab does not show "${text}" in ${selector}`, Math.max(500, LIVE_MS - (Date.now() - began)));
  const ms = Math.max(0, seen - (from.clicked || began));
  if (ms > LIVE_MS) throw new Error(`the other tab showed it after ${ms} ms, more than ${LIVE_MS}`);
  return ms;
}

// ---------------------------------------------------------------- the checks

const opens = (slice) => ["opens", async ({ tab }) => {
  const response = await tab.open(pathOf(slice));
  if (response?.status() !== 200) throw new Error(`GET ${pathOf(slice)} answered ${response?.status()}`);
  const now = new URL(tab.page.url()).pathname;
  if (now !== pathOf(slice)) throw new Error(`GET ${pathOf(slice)} ended on ${now}`);
}];

const looks = (slice) => ["is styled, with its link active in the sidebar", async ({ tab }) => {
  await assertLook(tab);
  if ((await attribute(tab.get(`nav-${slice}`), "aria-current")) !== "page") throw new Error(`nav-${slice} has no aria-current="page"`);
}];

/** slice id -> [name, check, name of the check it builds on (default: the first)][] */
const CHECKS = {
  foundation: [
    ["GET /health answers 200", async ({ base }) => {
      const { status } = await fetch(`${base}/health`, { signal: AbortSignal.timeout(STEP_MS) });
      if (status !== 200) throw new Error(`it answered ${status}`);
    }],
    ["a signed-out visitor is sent to /login", async ({ tab }) => {
      await tab.open("/");
      if (new URL(tab.page.url()).pathname !== "/login") throw new Error(`GET / ended on ${tab.page.url()}`);
      await tab.get("login-form").waitFor({ state: "visible" });
    }],
    ["the login page is styled", async ({ tab }) => {
      await tab.open("/login");
      await assertLook(tab, false);
    }, "a signed-out visitor is sent to /login"],
    ["a wrong password is refused with a message", async ({ tab, watch }) => {
      for (const status of [400, 401, 403, 422]) watch.allowed.add(status);
      await tab.signIn(ADA, "not-the-password");
      await tab.get("login-error").first().waitFor({ state: "visible" });
      watch.allowed.clear();
      await tab.open("/");
      if (new URL(tab.page.url()).pathname !== "/login") throw new Error("the visitor is signed in all the same");
    }, "a signed-out visitor is sent to /login"],
    ["ada signs in and lands on /", async ({ tab }) => {
      await tab.signIn(ADA);
      await until(() => new URL(tab.page.url()).pathname === "/", "the address after signing in should be /");
      await tab.get("page-title").first().waitFor({ state: "visible" });
      await tab.reload();
      if (new URL(tab.page.url()).pathname !== "/") throw new Error("the session is lost on a reload");
      await assertUser(tab, ADA);
    }, "a signed-out visitor is sent to /login"],
    ["the shell is styled and the sidebar links all ten screens", async ({ tab, shoot }) => {
      await assertLook(tab);
      for (const slice of SLICES) {
        const href = await tab.get(`nav-${slice}`).first().evaluate((link) => new URL(link.href, location.href).pathname);
        if (href !== pathOf(slice)) throw new Error(`nav-${slice} leads to ${href}, not ${pathOf(slice)}`);
      }
      await shoot("foundation");
    }, "ada signs in and lands on /"],
    ["nothing is wider than a phone", async ({ tab, shoot }) => {
      await tab.page.setViewportSize(MOBILE);
      try {
        await tab.open("/");
        await assertFits(tab, "/");
        await shoot("foundation-mobile");
      } finally {
        await tab.page.setViewportSize(DESKTOP);
      }
    }, "ada signs in and lands on /"],
    ["signing out ends the session", async ({ tab }) => {
      await tab.open("/");
      await tab.get("logout").first().click();
      await until(() => new URL(tab.page.url()).pathname === "/login", "the address after signing out should be /login");
      await tab.open("/");
      if (new URL(tab.page.url()).pathname !== "/login") throw new Error("/ still opens after signing out");
    }, "ada signs in and lands on /"],
    ["ben and claire can sign in", async ({ another }) => {
      for (const email of [BEN, CLAIRE]) {
        await assertUser(await another(email), email);
      }
    }, "ada signs in and lands on /"],
  ],

  overview: [
    opens("overview"),
    looks("overview"),
    ["an announcement appears and the numbers count it", async (t) => {
      const { tab, id } = t;
      const before = { all: await number(tab.get("kpi-announcements"), "kpi-announcements"), pinned: await number(tab.get("kpi-pinned"), "kpi-pinned"), today: await number(tab.get("kpi-today"), "kpi-today") };
      t.title = `Q1 planning is on Thursday ${id}`;
      await tab.create("announcement-form", { title: t.title, body: "Bring one bet and one thing to stop doing.", pinned: true }, "announcement-item", t.title);
      for (const [kpi, was] of [["kpi-announcements", before.all], ["kpi-pinned", before.pinned], ["kpi-today", before.today]]) {
        await until(async () => (await number(tab.get(kpi), kpi)) === was + 1, `${kpi} should go from ${was} to ${was + 1}`);
      }
    }],
    ["it is still there after a reload", async ({ tab, title }) => {
      await tab.reload();
      await there(tab.row("announcement-item", title), "the announcement is gone after a reload");
      const members = await number(tab.get("kpi-members"), "kpi-members");
      if (members < 3) throw new Error(`kpi-members is ${members}; three people are seeded`);
    }, "an announcement appears and the numbers count it"],
    ["another open tab follows without a reload", async (t) => {
      const { tab, id } = t;
      const second = await t.second();
      const before = await number(second.get("kpi-announcements"), "kpi-announcements");
      const title = `Office closed on Friday ${id}`;
      await reaches(tab, second, '[data-testid="announcement-item"]', title, () => tab.submit("announcement-form", { title, body: "Enjoy the long weekend.", pinned: false }));
      await until(async () => (await number(second.get("kpi-announcements"), "kpi-announcements")) === before + 1, "kpi-announcements in the other tab should count it too", 1_000);
    }],
  ],

  board: [
    opens("board"),
    looks("board"),
    ["a new card starts in To do and is counted", async (t) => {
      const { tab, id } = t;
      for (const column of ["todo", "doing", "done"]) await tab.get(`board-column-${column}`).waitFor({ state: "visible" });
      const before = await number(tab.get("board-count-todo"), "board-count-todo");
      for (const name of ["Write the changelog", "Fix the flaky import"]) await tab.create("board-create-form", { title: `${name} ${id}` }, "board-card", `${name} ${id}`);
      t.title = `Fix the flaky import ${id}`;
      t.card = (column, title = t.title) => tab.get(`board-column-${column}`).getByTestId("board-card").filter({ hasText: title });
      await there(t.card("todo"), "the new card is not in the column board-column-todo");
      await until(async () => (await number(tab.get("board-count-todo"), "board-count-todo")) === before + 2, `board-count-todo should go from ${before} to ${before + 2}`);
    }],
    ["a card moves right, right and left", async ({ tab, card }) => {
      const counts = () => Promise.all(["todo", "doing", "done"].map((column) => number(tab.get(`board-count-${column}`), `board-count-${column}`)));
      const before = await counts();
      for (const [from, to] of [["todo", "doing"], ["doing", "done"], ["done", "doing"]]) {
        await card(from).getByTestId(`card-move-${to}`).click();
        await there(card(to), `the card did not move from ${from} to ${to}`);
        await gone(card(from), `the card is still in ${from}`);
      }
      const expected = [before[0] - 1, before[1] + 1, before[2]].join(" ");
      await until(async () => (await counts()).join(" ") === expected || Promise.reject(new Error((await counts()).join(" "))), `the column counts should be ${expected}`);
    }, "a new card starts in To do and is counted"],
    ["it is where it was left after a reload", async ({ tab, card }) => {
      await tab.reload();
      await there(card("doing"), "the card is not in doing after a reload");
    }, "a card moves right, right and left"],
    ["live: a card created in one tab appears in the other", async (t) => {
      const { tab, id } = t;
      t.other = await t.second();
      t.liveTitle = `Ship the live board ${id}`;
      t.createdMs = await reaches(tab, t.other, '[data-testid="board-column-todo"] [data-testid="board-card"]', t.liveTitle, () => tab.submit("board-create-form", { title: t.liveTitle }));
    }],
    ["live: a card moved in one tab moves in the other", async (t) => {
      const { tab, card, other, liveTitle } = t;
      const button = card("todo", liveTitle).getByTestId("card-move-doing");
      await button.waitFor({ state: "visible" });
      const count = (await number(other.get("board-count-doing"), "board-count-doing")) + 1;
      t.result.live_sync_ms = await reaches(tab, other, '[data-testid="board-column-doing"] [data-testid="board-card"]', liveTitle, () => button.click());
      const copy = other.get("board-column-todo").getByTestId("board-card").filter({ hasText: liveTitle });
      await gone(copy, "the other tab still shows the card in todo as well");
      await until(async () => (await number(other.get("board-count-doing"), "board-count-doing")) === count, `board-count-doing in the other tab should be ${count}`, 1_000);
      await t.shoot("board-live-tab2", other);
    }, "live: a card created in one tab appears in the other"],
  ],

  tasks: [
    opens("tasks"),
    looks("tasks"),
    ["a blank title is refused with 422 and a visible message", async ({ tab, watch }) => {
      const rows = await tab.get("task-row").count();
      watch.allowed.add(422);
      tab.sent.length = 0;
      await tab.submit("task-create-form", { title: "" });
      const error = tab.get("form-error").first();
      await error.waitFor({ state: "visible" });
      if (!(await error.innerText()).trim()) throw new Error("form-error is empty");
      await tab.settled();
      const statuses = await Promise.all(tab.sent.map(async (request) => (await request.response())?.status()));
      if (!statuses.includes(422)) throw new Error(`the server should answer the form with 422; ${statuses.length ? `it answered ${statuses.join(", ")}` : "nothing was sent to it"}`);
      await tab.open("/tasks");
      watch.allowed.clear();
      if ((await tab.get("task-row").count()) !== rows) throw new Error("a task was created all the same");
    }],
    ["tasks are created", async (t) => {
      const { tab, id } = t;
      t.first = `Renew the TLS certificate ${id}`;
      t.last = `Call back Northwind ${id}`;
      await tab.create("task-create-form", { title: t.first }, "task-row", t.first);
      const row = await tab.create("task-create-form", { title: t.last }, "task-row", t.last);
      await hasData(row, "status", "open");
    }],
    ["done is one click and survives a reload", async ({ tab, first, last }) => {
      await tab.row("task-row", last).getByTestId("task-toggle").click();
      await hasData(tab.row("task-row", last), "status", "done");
      await tab.reload();
      await hasData(tab.row("task-row", last), "status", "done");
      await hasData(tab.row("task-row", first), "status", "open");
    }, "tasks are created"],
    ["the status filter shows open or done tasks only", async ({ tab, first, last }) => {
      for (const [filter, shows, hides] of [["open", first, last], ["done", last, first]]) {
        await tab.get(`task-filter-${filter}`).click();
        await gone(tab.row("task-row", hides), `the filter ${filter} still shows "${hides}"`);
        await there(tab.row("task-row", shows), `the filter ${filter} does not show "${shows}"`);
      }
      await tab.get("task-filter-all").click();
      await there(tab.row("task-row", first), "the filter all does not show the open task");
      await there(tab.row("task-row", last), "the filter all does not show the done task");
    }, "done is one click and survives a reload"],
    ["the search finds by title", async ({ tab, first, last, id }) => {
      await tab.open("/tasks");
      await tab.get("task-search").fill(`TLS certificate ${id}`);
      await tab.get("task-search").press("Enter");
      await gone(tab.row("task-row", last), `the search still shows "${last}"`);
      await there(tab.row("task-row", first), `the search does not show "${first}"`);
      if ((await tab.get("task-row").count()) !== 1) throw new Error("the search shows other tasks too");
      await tab.open("/tasks");
    }, "tasks are created"],
  ],

  projects: [
    opens("projects"),
    looks("projects"),
    ["a project gets a card with its colour and progress", async (t) => {
      const { tab, id } = t;
      t.name = `Mobile onboarding ${id}`;
      await tab.create("project-create-form", { name: `Billing migration ${id}`, color: "#f59e0b", progress: 25 }, "project-card", `Billing migration ${id}`);
      const card = await tab.create("project-create-form", { name: t.name, color: "#10b981", progress: 60 }, "project-card", t.name);
      await assertColor(card.getByTestId("project-color"), "#10b981", "project-color");
      await assertProgress(card.getByTestId("project-progress"), 60);
    }],
    ["it can be archived, which survives a reload", async ({ tab, name }) => {
      const card = tab.row("project-card", name);
      await hasData(card, "archived", "false");
      await card.getByTestId("project-archive").click();
      await hasData(card, "archived", "true");
      await tab.reload();
      await hasData(card, "archived", "true");
    }, "a project gets a card with its colour and progress"],
    ["and brought back", async ({ tab, name }) => {
      const card = tab.row("project-card", name);
      await card.getByTestId("project-archive").click();
      await hasData(card, "archived", "false");
      await tab.reload();
      await hasData(card, "archived", "false");
    }, "it can be archived, which survives a reload"],
  ],

  labels: [
    opens("labels"),
    looks("labels"),
    ["a label gets a chip in its colour", async (t) => {
      const { tab, id } = t;
      t.kept = `Customer ${id}`;
      t.dropped = `Blocked ${id}`;
      for (const [name, color] of [[t.kept, "#a78bfa"], [t.dropped, "#fb7185"], [`Quick win ${id}`, "#10b981"]]) {
        const item = await tab.create("label-create-form", { name, color }, "label-item", name);
        await assertColor(item.getByTestId("label-chip"), color, "label-chip");
      }
    }],
    ["it is still there after a reload", async ({ tab, kept }) => {
      await tab.reload();
      await assertColor(tab.row("label-item", kept).getByTestId("label-chip"), "#a78bfa", "label-chip after a reload");
    }, "a label gets a chip in its colour"],
    ["a label can be deleted for good", async ({ tab, kept, dropped }) => {
      await tab.row("label-item", dropped).getByTestId("label-delete").click();
      await gone(tab.row("label-item", dropped), "the deleted label is still shown");
      await tab.reload();
      await gone(tab.row("label-item", dropped), "the deleted label is back after a reload");
      await there(tab.row("label-item", kept), "another label was deleted too");
    }, "a label gets a chip in its colour"],
  ],

  team: [
    opens("team"),
    looks("team"),
    ["the three people are listed with their roles", async ({ tab }) => {
      for (const [email, role] of Object.entries(ROLES)) {
        const row = tab.row("member-row", email);
        await there(row, `there is no member-row with ${email}`);
        await hasData(row, "role", role);
        if (!(await row.getByTestId("role-badge").first().innerText()).toLowerCase().includes(role)) throw new Error(`the role-badge of ${email} does not say ${role}`);
      }
    }],
    ["the role filter narrows the list", async ({ tab }) => {
      await tab.get("team-filter-viewer").click();
      await gone(tab.row("member-row", BEN), "the filter viewer still shows ben");
      await there(tab.row("member-row", CLAIRE), "the filter viewer does not show claire");
      await tab.get("team-filter-all").click();
      await there(tab.row("member-row", BEN), "the filter all does not show ben");
    }, "the three people are listed with their roles"],
    ["an admin invites someone, which survives a reload", async (t) => {
      const { tab, id } = t;
      t.invitee = `invite-${id}@pulseboard.dev`;
      tab.sent.length = 0;
      await tab.create("team-invite-form", { email: t.invitee, role: "member" }, "member-row", t.invitee);
      await tab.settled();
      t.post = tab.sent.map(captured).find((request) => request.body.includes(`invite-${id}`));
      await tab.reload();
      await hasData(tab.row("member-row", t.invitee), "role", "member");
    }],
    ["a member may invite too", async (t) => {
      const ben = await t.another(BEN);
      await ben.open("/team");
      const email = `ben-${t.id}@pulseboard.dev`;
      await ben.create("team-invite-form", { email, role: "viewer" }, "member-row", email);
    }],
    ["a viewer sees the team and no form", async (t) => {
      t.claire = await t.another(CLAIRE);
      const response = await t.claire.open("/team");
      if (response?.status() !== 200) throw new Error(`GET /team answers a viewer with ${response?.status()}`);
      await there(t.claire.row("member-row", ADA), "a viewer does not see the team");
      await t.claire.get("team-readonly").first().waitFor({ state: "visible" });
      if (await t.claire.get("team-invite-form").count()) throw new Error("a viewer is shown the invite form");
    }],
    ["a viewer who posts the invite anyway gets 403", async (t) => {
      if (!t.post) throw new Error("the invite form sent no request with the e-mail address in its body");
      t.watch.allowed.add(403);
      const status = await replay(t.claire, t.post, `invite-${t.id}`, `viewer-${t.id}`);
      if (status !== 403) throw new Error(`${t.post.method} ${new URL(t.post.url).pathname} answered a viewer with ${status}`);
      await t.tab.open("/team");
      if (await t.tab.row("member-row", `viewer-${t.id}`).count()) throw new Error("the viewer's invite was stored all the same");
      t.watch.allowed.clear();
    }, "a viewer sees the team and no form", "an admin invites someone, which survives a reload"],
  ],

  feedback: [
    opens("feedback"),
    looks("feedback"),
    ["an idea is submitted, open and without votes", async (t) => {
      const { tab, id } = t;
      t.plain = `Keyboard shortcuts ${id}`;
      t.title = `Dark mode for exports ${id}`;
      await tab.create("feedback-form", { title: t.plain, details: "Moving cards without the mouse." }, "feedback-item", t.plain);
      const item = await tab.create("feedback-form", { title: t.title, details: "The PDF is blinding at night." }, "feedback-item", t.title);
      await hasData(item, "status", "open");
      const votes = await number(item.getByTestId("feedback-votes"), "feedback-votes");
      if (votes !== 0) throw new Error(`a new idea has ${votes} votes`);
    }],
    ["upvotes are counted and survive a reload", async ({ tab, title }) => {
      const votes = () => number(tab.row("feedback-item", title).getByTestId("feedback-votes"), "feedback-votes");
      for (const expected of [1, 2]) {
        await tab.row("feedback-item", title).getByTestId("feedback-upvote").click();
        await until(async () => (await votes()) === expected, `feedback-votes should be ${expected}`);
        await tab.settled();
      }
      await tab.reload();
      if ((await votes()) !== 2) throw new Error(`after a reload there are ${await votes()} votes, not 2`);
    }, "an idea is submitted, open and without votes"],
    ["it can be planned, and the filter follows", async ({ tab, title, plain }) => {
      await tab.row("feedback-item", title).getByTestId("feedback-set-planned").click();
      await hasData(tab.row("feedback-item", title), "status", "planned");
      await tab.settled();
      for (const [filter, shows, hides] of [["planned", title, plain], ["open", plain, title]]) {
        await tab.get(`feedback-filter-${filter}`).click();
        await gone(tab.row("feedback-item", hides), `the filter ${filter} still shows "${hides}"`);
        await there(tab.row("feedback-item", shows), `the filter ${filter} does not show "${shows}"`);
      }
      await tab.get("feedback-filter-shipped").click();
      await gone(tab.row("feedback-item", title), "the filter shipped shows a planned idea");
      await tab.get("feedback-filter-all").click();
      await there(tab.row("feedback-item", title), "the filter all does not show the planned idea");
    }, "an idea is submitted, open and without votes"],
  ],

  milestones: [
    opens("milestones"),
    looks("milestones"),
    ["milestones line up by due date", async (t) => {
      const { tab, id } = t;
      t.title = `Private beta ${id}`;
      await tab.create("milestone-create-form", { title: `Public launch ${id}`, due_date: "2027-06-30", progress: 10 }, "milestone-item", `Public launch ${id}`);
      const item = await tab.create("milestone-create-form", { title: t.title, due_date: "2027-03-15", progress: 45 }, "milestone-item", t.title);
      const due = await attribute(item.getByTestId("milestone-due"), "datetime");
      if (due !== "2027-03-15") throw new Error(`milestone-due should have datetime="2027-03-15", it has ${JSON.stringify(due)}`);
      await assertProgress(item.getByTestId("milestone-progress"), 45);
      const titles = await tab.row("milestone-item", id).allInnerTexts();
      if (!titles[0]?.includes(t.title)) throw new Error("the milestone due in March should come before the one due in June");
    }],
    ["one is completed, which survives a reload", async ({ tab, title }) => {
      const item = tab.row("milestone-item", title);
      await hasData(item, "status", "open");
      await item.getByTestId("milestone-toggle").click();
      await hasData(item, "status", "done");
      await tab.reload();
      await hasData(item, "status", "done");
    }, "milestones line up by due date"],
    ["and opened again", async ({ tab, title }) => {
      const item = tab.row("milestone-item", title);
      await item.getByTestId("milestone-toggle").click();
      await hasData(item, "status", "open");
      await tab.reload();
      await hasData(item, "status", "open");
    }, "one is completed, which survives a reload"],
  ],

  activity: [
    opens("activity"),
    looks("activity"),
    ["events are logged, the newest first", async (t) => {
      const { tab, id } = t;
      t.deploy = `Deployed web 4.2.0 ${id}`;
      t.alert = `Checkout latency above 800 ms ${id}`;
      await tab.create("activity-create-form", { kind: "deploy", message: t.deploy }, "activity-item", t.deploy);
      const item = await tab.create("activity-create-form", { kind: "alert", message: t.alert }, "activity-item", t.alert);
      await hasData(item, "kind", "alert");
      await tab.reload();
      await there(tab.row("activity-item", t.deploy), "the first event is gone after a reload");
      if (!(await tab.get("activity-item").first().innerText()).includes(t.alert)) throw new Error("the newest event is not the first in the list");
    }],
    ["the filter shows one kind only", async ({ tab, deploy, alert }) => {
      for (const [filter, shows, hides] of [["deploy", deploy, alert], ["alert", alert, deploy]]) {
        await tab.get(`activity-filter-${filter}`).click();
        await gone(tab.row("activity-item", hides), `the filter ${filter} still shows "${hides}"`);
        await there(tab.row("activity-item", shows), `the filter ${filter} does not show "${shows}"`);
      }
      await tab.get("activity-filter-note").click();
      await gone(tab.row("activity-item", alert), "the filter note shows an alert");
      await tab.get("activity-filter-all").click();
      await there(tab.row("activity-item", deploy), "the filter all does not show the deploy");
    }, "events are logged, the newest first"],
    ["another open tab follows without a reload", async (t) => {
      const { tab, id } = t;
      await tab.open("/activity");
      const second = await t.second();
      const message = `Handover: search is back to normal ${id}`;
      await reaches(tab, second, '[data-testid="activity-item"]', message, () => tab.submit("activity-create-form", { kind: "note", message }));
    }],
  ],

  settings: [
    opens("settings"),
    looks("settings"),
    ["name and accent are saved and shown after a reload", async (t) => {
      const { tab, id } = t;
      t.name = `Northwind, "Labs" ${id}`;
      await tab.submit("settings-form", { workspace_name: t.name, accent: "violet" });
      await tab.get("settings-saved").first().waitFor({ state: "visible" });
      await tab.open("/settings");
      const form = tab.get("settings-form");
      const saved = [await form.locator('[name="workspace_name"]').inputValue(), await form.locator('[name="accent"]').inputValue()];
      if (saved[0] !== t.name || saved[1] !== "violet") throw new Error(`the form shows ${JSON.stringify(saved)} after a reload`);
      await assertColor(tab.get("accent-swatch"), ACCENTS.violet, "accent-swatch");
    }],
    ["one click downloads the CSV", async ({ tab, name }) => {
      const [download] = await Promise.all([tab.page.waitForEvent("download", { timeout: STEP_MS }), tab.get("settings-export").first().click()]);
      const path = new URL(download.url()).pathname;
      if (path !== "/settings/export.csv") throw new Error(`the download came from ${path}`);
      const rows = parseCsv(readFileSync(await download.path(), "utf8"));
      const expected = [["workspace_name", "accent"], [name, "violet"]];
      if (JSON.stringify(rows) !== JSON.stringify(expected)) throw new Error(`the file holds ${JSON.stringify(rows)}, not ${JSON.stringify(expected)}`);
      const [status, type] = await tab.page.evaluate(async () => {
        const response = await fetch("/settings/export.csv");
        return [response.status, response.headers.get("content-type") ?? ""];
      });
      if (status !== 200 || !type.startsWith("text/csv")) throw new Error(`GET /settings/export.csv answered ${status} with ${type || "no content type"}`);
    }, "name and accent are saved and shown after a reload"],
  ],
};

/** A progress bar says its value and draws it. */
async function assertProgress(bar, value) {
  const now = await attribute(bar, "aria-valuenow");
  if (Number(now) !== value) throw new Error(`the progress bar should have aria-valuenow="${value}", it has ${JSON.stringify(now)}`);
  const share = await bar.first().evaluate((element) => {
    const fill = element.firstElementChild;
    return fill ? (100 * fill.getBoundingClientRect().width) / element.clientWidth : 0;
  });
  if (Math.abs(share - value) > 4) throw new Error(`the filled part of the progress bar is ${Math.round(share)} % wide, not ${value} %`);
}

/** What a page sent, as data that can be sent again. */
function captured(request) {
  const headers = {};
  for (const [name, value] of Object.entries(request.headers())) {
    if (/^(accept|content-type|next-action|next-router-state-tree|x-requested-with|turbo-frame)$/.test(name)) headers[name] = value;
  }
  const bytes = request.postDataBuffer() ?? Buffer.alloc(0);
  return { url: request.url(), method: request.method(), headers, body: bytes.toString("latin1") };
}

/**
 * Send a captured request from the page of someone else: their cookies, their origin and, where the page has
 * one, their own CSRF token in place of the first person's. So a refusal is about who they are.
 */
function replay(tab, request, find, put) {
  const body = Buffer.from(request.body.replaceAll(find, put), "latin1").toString("base64");
  return tab.page.evaluate(async ({ url, method, headers, body }) => {
    const token = document.querySelector('meta[name="csrf-token"]')?.content;
    const bytes = Uint8Array.from(atob(body), (c) => c.charCodeAt(0));
    const response = await fetch(url, { method, headers: { ...headers, ...(token ? { "x-csrf-token": token } : {}) }, body: bytes });
    return response.status;
  }, { ...request, body });
}

// ---------------------------------------------------------------- running them

const within = (promise, ms) => {
  let timer;
  const late = new Promise((_, fail) => (timer = setTimeout(() => fail(new Error(`it took more than ${ms} ms`)), ms)));
  return Promise.race([promise, late]).finally(() => clearTimeout(timer));
};

async function judgeSlice(slice, { browser, base, id, requested, shots, sessions }) {
  const began = Date.now();
  const watch = new Watch(requested);
  const contexts = [];
  const result = { ok: false, ms: 0, checks_passed: 0, checks_total: CHECKS[slice].length + 1, error: null, screenshot: null, console_errors: watch.consoleErrors, page_errors: watch.pageErrors, checks: [] };

  const newTab = async (context) => new Tab(await context.newPage(), base, watch);
  const newContext = async (storageState) => {
    const context = await browser.newContext({ viewport: DESKTOP, deviceScaleFactor: 1, colorScheme: "dark", reducedMotion: "reduce", acceptDownloads: true, storageState });
    context.setDefaultTimeout(STEP_MS);
    context.setDefaultNavigationTimeout(15_000);
    contexts.push(context);
    return context;
  };
  /** A tab signed in as this person, in a browser context of their own. Signing in happens once per run. */
  const another = async (email) => {
    const context = await newContext(sessions.get(email));
    const tab = await newTab(context);
    if (!sessions.has(email)) {
      await tab.signIn(email);
      await until(() => new URL(tab.page.url()).pathname === "/", `${email} could not sign in: the address should become /`);
      await tab.ready();
      sessions.set(email, await context.storageState());
    } else if (slice === "foundation") await tab.open("/");
    return tab;
  };
  const shoot = async (name, tab = t.tab) => {
    if (!shots) return null;
    const file = join(shots, `${name}.png`);
    await tab.page.evaluate(() => window.scrollTo(0, 0));
    await tab.page.screenshot({ path: file, animations: "disabled" });
    if (name === slice) result.screenshot = file;
    return file;
  };

  const t = { base, id, watch, result, shoot, another };
  /** A second tab of the same browser on the same screen, given a moment to connect. */
  t.second = async () => {
    const tab = await newTab(t.tab.page.context());
    await tab.open(pathOf(slice));
    await sleep(700);
    return tab;
  };

  const record = (name, error) => {
    result.checks.push({ name, ok: !error, error });
    if (error) result.error ??= `${name}: ${error}`;
    else result.checks_passed++;
  };

  let broken = null;
  try {
    t.tab = slice === "foundation" ? await newTab(await newContext()) : await another(ADA);
    // The moment of a click, from the page's own clock, told before the click can lead anywhere.
    await t.tab.page.exposeFunction("__judgeClicked", (at) => (t.tab.clicked = at));
    await t.tab.page.addInitScript(() => addEventListener("click", () => window.__judgeClicked?.(Date.now()), true));
  } catch (error) {
    broken = firstLine(error);
  }

  const failed = new Set();
  for (const [name, check, ...builtOn] of CHECKS[slice]) {
    const needs = builtOn.length ? builtOn : slice === "foundation" ? [] : CHECKS[slice][0][0] === name ? [] : [CHECKS[slice][0][0]];
    const missing = needs.find((need) => failed.has(need));
    let error = broken ?? (missing ? `not tried, because this failed: ${missing}` : null);
    if (!error) {
      try {
        await within(check(t), CHECK_MS);
      } catch (thrown) {
        error = firstLine(thrown) || "failed";
        if (shots && !result.screenshot) await shoot(slice).catch(() => {});
        // Start the next check from a clean page.
        watch.allowed.clear();
        if (slice !== "foundation") await t.tab.open(pathOf(slice)).catch(() => {});
      }
    }
    if (error) failed.add(name);
    record(name, error);
  }
  if (shots && t.tab && slice !== "foundation" && !failed.size) await shoot(slice).catch(() => {});
  if (shots && t.tab && !result.screenshot) await shoot(slice).catch(() => {});

  const noise = [...watch.consoleErrors.map((text) => `console: ${text}`), ...watch.pageErrors.map((text) => `uncaught: ${text}`)];
  record("no error on the console, none uncaught", broken ? "not tried, because the page could not be opened" : noise.length ? noise.slice(0, 3).join(" | ") : null);

  await Promise.all(contexts.map((context) => context.close().catch(() => {})));
  result.ok = result.checks_passed === result.checks_total;
  result.ms = Date.now() - began;
  return result;
}

export async function judge({ url, slices, screenshots }) {
  const base = url.replace(/\/+$/, "");
  const requested = ["foundation", ...SLICES].filter((slice) => slices.includes(slice));
  const shots = screenshots ? resolve(screenshots) : null;
  if (shots) mkdirSync(shots, { recursive: true });
  const id = Date.now().toString(36).slice(-6);
  const report = { url: base, ok: false, passed: 0, total: 0, console_errors: 0, page_errors: 0, live_sync_passed: null, live_sync_ms: null, browser: null, slices: {} };

  const browser = await launch();
  report.browser = `Chromium ${browser.version()}`;
  try {
    const sessions = new Map();
    for (const slice of requested) {
      report.slices[slice] = await judgeSlice(slice, { browser, base, id, requested, shots, sessions });
    }
  } finally {
    await browser.close();
  }

  const results = Object.entries(report.slices);
  const product = results.filter(([slice]) => slice !== "foundation");
  const counted = product.length ? product : results;
  report.passed = counted.filter(([, result]) => result.ok).length;
  report.total = counted.length;
  report.ok = results.every(([, result]) => result.ok);
  report.console_errors = results.reduce((sum, [, result]) => sum + result.console_errors.length, 0);
  report.page_errors = results.reduce((sum, [, result]) => sum + result.page_errors.length, 0);
  if (report.slices.board) {
    report.live_sync_passed = report.slices.board.checks.filter(({ name }) => name.startsWith("live:")).every(({ ok }) => ok);
    report.live_sync_ms = report.slices.board.live_sync_ms ?? null;
  }
  return report;
}

function usage(message) {
  console.error(`judge: ${message}\nusage: node judge.mjs --url <url> --slices <all|foundation|${SLICES.join(",")}> [--screenshots <dir>] [--json-out <file>]`);
  process.exit(2);
}

async function main() {
  let options;
  try {
    ({ values: options } = parseArgs({
      options: {
        url: { type: "string", default: "http://127.0.0.1:4100" },
        slices: { type: "string", default: "all" },
        screenshots: { type: "string" },
        "json-out": { type: "string" },
      },
    }));
  } catch (error) {
    usage(firstLine(error));
  }
  if (!URL.canParse(options.url)) usage(`${options.url} is not a URL`);
  const slices = [...new Set(options.slices.split(",").map((name) => name.trim()).filter(Boolean).flatMap((name) => (name === "all" ? ["foundation", ...SLICES] : name)))];
  const unknown = slices.filter((name) => name !== "foundation" && !SLICES.includes(name));
  if (unknown.length || !slices.length) usage(unknown.length ? `there is no slice ${unknown.join(", ")}` : "no slice was named");

  let report;
  try {
    report = await judge({ url: options.url, slices, screenshots: options.screenshots });
  } catch (error) {
    console.error(`judge: ${plain(error.message)}`);
    process.exit(2);
  }
  for (const [slice, result] of Object.entries(report.slices)) {
    console.log(`${result.ok ? "pass" : "FAIL"}  ${slice.padEnd(11)} ${result.checks_passed}/${result.checks_total}  ${String(result.ms).padStart(6)} ms${result.live_sync_ms != null ? `  live ${result.live_sync_ms} ms` : ""}`);
    for (const { name, ok, error } of result.checks) if (!ok) console.log(`      - ${name}: ${error}`);
  }
  console.log(`judge: ${report.passed} of ${report.total} passed · ${report.console_errors} console errors · ${report.page_errors} uncaught · ${report.browser}`);
  const json = `${JSON.stringify(report, null, 2)}\n`;
  if (options["json-out"]) {
    mkdirSync(dirname(resolve(options["json-out"])), { recursive: true });
    writeFileSync(options["json-out"], json);
  } else console.log(json);
  process.exitCode = report.ok ? 0 : 1;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) await main();
