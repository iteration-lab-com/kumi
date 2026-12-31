// Client island for Real-Time Kanban + Mini-ERP Stress Test.
// Handles optimistic drag-and-drop, exact cross-window SSE sync latency HUD,
// live presence heartbeats, card detail/comments modal, 409 conflict resolution,
// and 1-click stress controls.

interface IslandProps {
  board_id: number;
  viewer_id: number;
  viewer_role: string;
  can_write: boolean;
  can_delete: boolean;
  total_cards: number;
  latest_sent_at: number;
  latest_card_id: number;
  latest_card_version: number;
  columns: Array<{ id: number; name: string; position: number }>;
}

const propsEl = () => document.getElementById("kumi-island-props");
function readProps(): IslandProps {
  return JSON.parse(propsEl()!.textContent || "{}") as IslandProps;
}

const SESSION_KEY = (() => {
  const k = "kumi_kanban_tab_id";
  let v = sessionStorage.getItem(k);
  if (!v) {
    v = "tab-" + Math.random().toString(36).slice(2, 10);
    sessionStorage.setItem(k, v);
  }
  return v;
})();

const latencies: number[] = [];
const ownSentAt = new Set<number>();
const inFlightMoves = new Set<number>();
let lastSeenMutationKey = "";
let activeCardId: number | null = null;
let dragCardId: number | null = null;
let conflictServerVersion: number | null = null;

function toast(msg: string, tone: "info" | "ok" | "warn" | "err" = "info") {
  const root = document.getElementById("toast-root");
  if (!root) return;
  while (root.children.length >= 3) {
    root.firstElementChild?.remove();
  }
  const colors = {
    info: "border-slate-700 bg-slate-900 text-slate-100",
    ok: "border-emerald-500/40 bg-emerald-950/95 text-emerald-200",
    warn: "border-amber-500/40 bg-amber-950/95 text-amber-200",
    err: "border-rose-500/40 bg-rose-950/95 text-rose-200",
  }[tone];
  const el = document.createElement("div");
  el.className = `rounded-lg border px-3 py-2 text-xs shadow-xl transition ${colors}`;
  el.textContent = msg;
  root.appendChild(el);
  setTimeout(() => el.remove(), 4200);
}

function percentile(arr: number[], p: number): number {
  if (arr.length === 0) return 0;
  const s = [...arr].sort((a, b) => a - b);
  const idx = Math.min(s.length - 1, Math.max(0, Math.ceil(s.length * p) - 1));
  return s[idx];
}

function recordSyncLatency(sentAt: number, source: "self" | "remote") {
  if (!sentAt || sentAt <= 0) return;
  const delta = Math.max(0, Math.round(Date.now() - sentAt));
  // Ignore stale timestamps from older seeded rows (> 30s old)
  if (delta > 30000) return;
  latencies.push(delta);
  if (latencies.length > 50) latencies.shift();
  const lastEl = document.getElementById("hud-last");
  const p50El = document.getElementById("hud-p50");
  const p95El = document.getElementById("hud-p95");
  const countEl = document.getElementById("hud-count");
  if (lastEl) {
    lastEl.textContent = `${delta} ms (${source})`;
  }
  if (p50El) p50El.textContent = `${percentile(latencies, 0.5)} ms`;
  if (p95El) p95El.textContent = `${percentile(latencies, 0.95)} ms`;
  if (countEl) countEl.textContent = String(latencies.length);
}

async function apiJson(url: string, method: string, body?: Record<string, unknown>) {
  const res = await fetch(url, {
    method,
    headers: {
      "Content-Type": "application/json",
      Accept: "application/json",
    },
    body: body ? JSON.stringify(body) : undefined,
  });
  let data: any = null;
  try {
    data = await res.json();
  } catch {
    data = null;
  }
  return { status: res.status, ok: res.ok, data };
}

async function sendPresence() {
  const p = readProps();
  try {
    await apiJson(`/api/boards/${p.board_id}/presence`, "POST", {
      session_key: SESSION_KEY,
      active_card_id: activeCardId,
    });
  } catch {
    // ignore transient offline errors
  }
}

async function moveCard(cardId: number, targetColId: number, targetPos: number, expectedVersion: number) {
  if (inFlightMoves.has(cardId)) return false;
  inFlightMoves.add(cardId);
  const sentAt = Date.now();
  ownSentAt.add(sentAt);
  // Optimistic DOM move right away!
  const cardEl = document.getElementById(`card-${cardId}`);
  const targetZone = document.querySelector(`.kanban-dropzone[data-col-id="${targetColId}"]`);
  const origParent = cardEl?.parentElement ?? null;
  const origNext = cardEl?.nextSibling ?? null;
  if (cardEl && targetZone) {
    cardEl.classList.add("opacity-60", "ring-1", "ring-blue-500/60");
    targetZone.prepend(cardEl);
  }

  try {
    const t0 = performance.now();
    const { status, ok, data } = await apiJson(`/api/cards/${cardId}/move`, "POST", {
      target_column_id: targetColId,
      target_position: targetPos,
      expected_version: expectedVersion,
      client_sent_at: sentAt,
    });
    const rtt = Math.round(performance.now() - t0);

    if (cardEl) cardEl.classList.remove("opacity-60", "ring-1", "ring-blue-500/60");
    if (!ok) {
      // Roll back optimistic move
      if (cardEl && origParent) {
        origParent.insertBefore(cardEl, origNext);
      }
      if (status === 409) {
        toast(`409 Conflict: ${data?.message || "Card modified concurrently"}`, "warn");
      } else if (status === 403) {
        toast("403 Forbidden: Your role cannot move cards.", "err");
      } else {
        toast(`Move failed (${status}): ${data?.message || "unknown error"}`, "err");
      }
      return false;
    }
    toast(`Moved #${cardId} → v${data.version} in ${rtt} ms (reindexed ${data.reindexed}, audit + job queued)`, "ok");
    return true;
  } finally {
    inFlightMoves.delete(cardId);
  }
}

async function openCardModal(cardId: number) {
  activeCardId = cardId;
  void sendPresence();
  const modal = document.getElementById("card-modal");
  const conflictBox = document.getElementById("cm-conflict");
  conflictBox?.classList.add("hidden");
  conflictServerVersion = null;

  const { ok, status, data } = await apiJson(`/api/cards/${cardId}`, "GET");
  if (!ok || !data) {
    toast(`Could not load card #${cardId} (${status})`, "err");
    return;
  }
  (document.getElementById("cm-heading")!).textContent = `Card #${data.id} · ${data.column_name}`;
  (document.getElementById("cm-version-badge")!).textContent = `v${data.version}`;
  (document.getElementById("cm-id") as HTMLInputElement).value = String(data.id);
  (document.getElementById("cm-expected-version") as HTMLInputElement).value = String(data.version);
  (document.getElementById("cm-title") as HTMLInputElement).value = data.title;
  (document.getElementById("cm-desc") as HTMLTextAreaElement).value = data.description || "";
  (document.getElementById("cm-priority") as HTMLSelectElement).value = data.priority;
  (document.getElementById("cm-assignee") as HTMLSelectElement).value = data.assignee_id ? String(data.assignee_id) : "";

  const commentsEl = document.getElementById("cm-comments")!;
  commentsEl.innerHTML = "";
  if (!data.comments || data.comments.length === 0) {
    const empty = document.createElement("div");
    empty.className = "text-xs text-slate-500";
    empty.textContent = "No comments yet.";
    commentsEl.appendChild(empty);
  } else {
    for (const c of data.comments) {
      const row = document.createElement("div");
      row.className = "rounded-lg border border-slate-800 bg-slate-950/80 p-2 text-xs";
      const author = document.createElement("div");
      author.className = "font-medium text-slate-200 mb-0.5";
      author.textContent = c.author_name;
      const body = document.createElement("div");
      body.className = "text-slate-300";
      body.textContent = c.body;
      row.append(author, body);
      commentsEl.appendChild(row);
    }
  }
  modal?.classList.remove("hidden");
}

function closeModals() {
  document.getElementById("create-modal")?.classList.add("hidden");
  document.getElementById("card-modal")?.classList.add("hidden");
  if (activeCardId !== null) {
    activeCardId = null;
    void sendPresence();
  }
}

let dndBound = false;
function bindBoardEvents() {
  if (dndBound) return;
  dndBound = true;

  // Delegated drag-and-drop listeners survive Kumi live SSE morphs cleanly without stacking
  document.addEventListener("dragstart", (e) => {
    const el = (e.target as HTMLElement | null)?.closest<HTMLElement>(".kanban-card");
    if (!el) return;
    dragCardId = Number(el.dataset.cardId);
    el.classList.add("opacity-40");
    e.dataTransfer?.setData("text/plain", String(dragCardId));
  });

  document.addEventListener("dragend", (e) => {
    const el = (e.target as HTMLElement | null)?.closest<HTMLElement>(".kanban-card");
    if (el) el.classList.remove("opacity-40");
    document.querySelectorAll<HTMLElement>(".kanban-dropzone").forEach((z) => {
      z.classList.remove("bg-blue-500/10", "ring-1", "ring-blue-500/40");
    });
    dragCardId = null;
  });

  document.addEventListener("dragover", (e) => {
    const zone = (e.target as HTMLElement | null)?.closest<HTMLElement>(".kanban-dropzone");
    if (!zone) return;
    e.preventDefault();
    zone.classList.add("bg-blue-500/10", "ring-1", "ring-blue-500/40");
  });

  document.addEventListener("dragleave", (e) => {
    const zone = (e.target as HTMLElement | null)?.closest<HTMLElement>(".kanban-dropzone");
    if (!zone) return;
    if (e.relatedTarget && zone.contains(e.relatedTarget as Node)) return;
    zone.classList.remove("bg-blue-500/10", "ring-1", "ring-blue-500/40");
  });

  document.addEventListener("drop", async (e) => {
    const zone = (e.target as HTMLElement | null)?.closest<HTMLElement>(".kanban-dropzone");
    if (!zone) return;
    e.preventDefault();
    zone.classList.remove("bg-blue-500/10", "ring-1", "ring-blue-500/40");
    const cid = dragCardId || Number(e.dataTransfer?.getData("text/plain"));
    if (!cid) return;
    const cardEl = document.getElementById(`card-${cid}`);
    const targetColId = Number(zone.dataset.colId);
    const expectedVersion = Number(cardEl?.dataset.version || "1");
    await moveCard(cid, targetColId, 0, expectedVersion);
  });
}

function handleLiveUpdate() {
  bindBoardEvents();
  const app = document.getElementById("board-app");
  if (!app) return;
  const sentAt = Number(app.dataset.latestSentAt || "0");
  const cid = app.dataset.latestCardId || "0";
  const ver = app.dataset.latestVersion || "0";
  const key = `${cid}:${ver}:${sentAt}`;
  if (sentAt > 0 && key !== lastSeenMutationKey) {
    lastSeenMutationKey = key;
    const isSelf = ownSentAt.has(sentAt);
    recordSyncLatency(sentAt, isSelf ? "self" : "remote");
    if (isSelf) ownSentAt.delete(sentAt);
  }
  // If user has a card modal open and another window updated the card, refresh comments/badge subtly!
  if (activeCardId !== null && Number(cid) === activeCardId) {
    const badge = document.getElementById("cm-version-badge");
    const expected = Number((document.getElementById("cm-expected-version") as HTMLInputElement)?.value || "0");
    if (badge && Number(ver) > expected) {
      badge.textContent = `editing v${expected} (server now v${ver}!)`;
      badge.className = "rounded bg-amber-500/20 border border-amber-500/40 px-2 py-0.5 font-mono text-[11px] text-amber-300";
    }
  }
}

let initialized = false;
function init() {
  bindBoardEvents();
  const app = document.getElementById("board-app");
  if (app) {
    lastSeenMutationKey = `${app.dataset.latestCardId || "0"}:${app.dataset.latestVersion || "0"}:${app.dataset.latestSentAt || "0"}`;
  }
  if (initialized) return;
  initialized = true;

  // Event delegation for clicks (survives live morphs cleanly)
  document.addEventListener("click", async (e) => {
    const btn = (e.target as HTMLElement | null)?.closest<HTMLElement>("[data-cmd]");
    if (!btn) return;
    const action = btn.dataset.cmd;
    const p = readProps();

    if (action === "open-create") {
      document.getElementById("create-modal")?.classList.remove("hidden");
    } else if (action === "close-modals") {
      closeModals();
    } else if (action === "open-card") {
      await openCardModal(Number(btn.dataset.cardId));
    } else if (action === "quick-move") {
      const cid = Number(btn.dataset.cardId);
      const dir = Number(btn.dataset.dir);
      const cardEl = document.getElementById(`card-${cid}`);
      if (!cardEl) return;
      const curColId = Number(cardEl.dataset.columnId);
      const cols = p.columns;
      const idx = cols.findIndex((c) => c.id === curColId);
      const nextIdx = idx + dir;
      if (nextIdx < 0 || nextIdx >= cols.length) {
        toast("Card is already at the edge column.", "info");
        return;
      }
      await moveCard(cid, cols[nextIdx].id, 0, Number(cardEl.dataset.version || "1"));
    } else if (action === "seed-10k") {
      btn.textContent = "Seeding 10,000...";
      const sentAt = Date.now();
      ownSentAt.add(sentAt);
      const t0 = performance.now();
      const { ok, status, data } = await apiJson(`/api/boards/${p.board_id}/seed`, "POST", {
        mode: "seed",
        count: 10000,
        client_sent_at: sentAt,
      });
      const ms = Math.round(performance.now() - t0);
      btn.textContent = "Seed 10,000 Cards";
      if (ok) {
        toast(`Seeded ${data.inserted.toLocaleString()} cards + FTS5 index in ${ms} ms (total: ${data.total_cards.toLocaleString()})`, "ok");
      } else {
        toast(`Seed failed (${status}): ${data?.message || ""}`, "err");
      }
    } else if (action === "reset-board") {
      const sentAt = Date.now();
      ownSentAt.add(sentAt);
      const { ok, data } = await apiJson(`/api/boards/${p.board_id}/seed`, "POST", {
        mode: "reset",
        client_sent_at: sentAt,
      });
      if (ok) toast(`Reset board to ${data.total_cards} starter cards.`, "ok");
    } else if (action === "burst-moves") {
      const firstCard = document.querySelector<HTMLElement>(".kanban-card");
      if (!firstCard) {
        toast("No card found to move.", "warn");
        return;
      }
      const cid = Number(firstCard.dataset.cardId);
      let ver = Number(firstCard.dataset.version || "1");
      const cols = p.columns;
      const t0 = performance.now();
      let okCount = 0;
      for (let i = 0; i < 20; i++) {
        const target = cols[(i + 1) % cols.length].id;
        const sentAt = Date.now();
        ownSentAt.add(sentAt);
        const r = await apiJson(`/api/cards/${cid}/move`, "POST", {
          target_column_id: target,
          target_position: 0,
          expected_version: ver,
          client_sent_at: sentAt,
        });
        if (r.ok && r.data) {
          ver = r.data.version;
          okCount++;
        } else {
          break;
        }
      }
      const ms = Math.round(performance.now() - t0);
      toast(`Burst completed: ${okCount}/20 atomic moves in ${ms} ms (${Math.round(ms / Math.max(1, okCount))} ms/move)`, "ok");
    } else if (action === "test-conflict") {
      const firstCard = document.querySelector<HTMLElement>(".kanban-card");
      if (!firstCard) return;
      const cid = Number(firstCard.dataset.cardId);
      const curVer = Number(firstCard.dataset.version || "1");
      // First advance the card by 1 version, then open modal with stale version or send stale edit directly
      const sentAt = Date.now();
      ownSentAt.add(sentAt);
      const r1 = await apiJson(`/api/cards/${cid}/update`, "POST", {
        title: (firstCard.querySelector("button")?.textContent || "Card").trim(),
        description: "Updated by Window A",
        priority: "urgent",
        expected_version: curVer,
        client_sent_at: sentAt,
      });
      if (!r1.ok) {
        toast(`Setup failed (${r1.status})`, "err");
        return;
      }
      const r2 = await apiJson(`/api/cards/${cid}/update`, "POST", {
        title: "Stale Window B edit",
        description: "Using stale version",
        priority: "low",
        expected_version: curVer,
        client_sent_at: Date.now(),
      });
      if (r2.status === 409) {
        toast(`409 Conflict verified! Expected v${curVer}, server at v${r2.data?.current?.version}.`, "warn");
      } else {
        toast(`Unexpected status ${r2.status}`, "err");
      }
    } else if (action === "test-viewer-rbac") {
      const firstCard = document.querySelector<HTMLElement>(".kanban-card");
      if (!firstCard) return;
      const cid = Number(firstCard.dataset.cardId);
      const r = await apiJson(`/api/cards/${cid}/move`, "POST", {
        target_column_id: p.columns[0].id,
        target_position: 0,
        expected_version: Number(firstCard.dataset.version || "1"),
      });
      if (r.status === 403) {
        toast("RBAC verified: Viewer mutation cleanly refused with HTTP 403 Forbidden.", "ok");
      } else {
        toast(`Unexpected RBAC status: ${r.status}`, "err");
      }
    }
  });

  // Create card submit
  document.getElementById("create-card-form")?.addEventListener("submit", async (e) => {
    e.preventDefault();
    const form = e.currentTarget as HTMLFormElement;
    const fd = new FormData(form);
    const p = readProps();
    const sentAt = Date.now();
    ownSentAt.add(sentAt);
    const aid = String(fd.get("assignee_id") || "");
    const { ok, status, data } = await apiJson("/api/cards", "POST", {
      board_id: p.board_id,
      column_id: Number(fd.get("column_id")),
      title: String(fd.get("title") || ""),
      description: String(fd.get("description") || ""),
      priority: String(fd.get("priority") || "medium"),
      assignee_id: aid ? Number(aid) : null,
      client_sent_at: sentAt,
    });
    if (ok) {
      form.reset();
      closeModals();
      toast(`Created card #${data.id} (audit + job queued)`, "ok");
    } else {
      toast(`Create failed (${status}): ${data?.message || ""}`, "err");
    }
  });

  // Edit card submit (with 409 conflict handling)
  document.getElementById("edit-card-form")?.addEventListener("submit", async (e) => {
    e.preventDefault();
    const id = Number((document.getElementById("cm-id") as HTMLInputElement).value);
    const expectedVersion = Number((document.getElementById("cm-expected-version") as HTMLInputElement).value);
    const title = (document.getElementById("cm-title") as HTMLInputElement).value;
    const description = (document.getElementById("cm-desc") as HTMLTextAreaElement).value;
    const priority = (document.getElementById("cm-priority") as HTMLSelectElement).value;
    const aid = (document.getElementById("cm-assignee") as HTMLSelectElement).value;
    const sentAt = Date.now();
    ownSentAt.add(sentAt);
    const { ok, status, data } = await apiJson(`/api/cards/${id}/update`, "POST", {
      title,
      description,
      priority,
      assignee_id: aid ? Number(aid) : null,
      expected_version: expectedVersion,
      client_sent_at: sentAt,
    });
    if (ok) {
      toast(`Saved card #${id} → v${data.version}`, "ok");
      closeModals();
    } else if (status === 409 && data?.current) {
      conflictServerVersion = data.current.version;
      const box = document.getElementById("cm-conflict")!;
      (document.getElementById("cm-conflict-msg")!).textContent = data.message;
      (document.getElementById("cm-conflict-server")!).textContent =
        `Server v${data.current.version}: "${data.current.title}" [${data.current.priority}] — ${data.current.description || "(no description)"}`;
      box.classList.remove("hidden");
      toast("409 Conflict: review server version in modal.", "warn");
    } else if (status === 403) {
      toast("403 Forbidden: Viewers cannot edit cards.", "err");
    } else {
      toast(`Save failed (${status}): ${data?.message || ""}`, "err");
    }
  });

  document.getElementById("cm-conflict-reload")?.addEventListener("click", async () => {
    const id = Number((document.getElementById("cm-id") as HTMLInputElement).value);
    await openCardModal(id);
    toast("Reloaded latest server version.", "info");
  });

  document.getElementById("cm-conflict-force")?.addEventListener("click", () => {
    if (conflictServerVersion !== null) {
      (document.getElementById("cm-expected-version") as HTMLInputElement).value = String(conflictServerVersion);
      document.getElementById("edit-card-form")?.dispatchEvent(new Event("submit", { cancelable: true, bubbles: true }));
    }
  });

  // Delete card (admin only -> proves RBAC!)
  document.getElementById("cm-delete-btn")?.addEventListener("click", async () => {
    const id = Number((document.getElementById("cm-id") as HTMLInputElement).value);
    const { ok, status, data } = await apiJson(`/api/cards/${id}`, "DELETE");
    if (ok) {
      closeModals();
      toast(`Deleted card #${id} (admin RBAC verified)`, "ok");
    } else if (status === 403) {
      toast("403 Forbidden: Only Admins can delete cards (Members & Viewers refused).", "warn");
    } else {
      toast(`Delete failed (${status}): ${data?.message || ""}`, "err");
    }
  });

  // Add comment
  document.getElementById("comment-form")?.addEventListener("submit", async (e) => {
    e.preventDefault();
    const id = Number((document.getElementById("cm-id") as HTMLInputElement).value);
    const input = document.getElementById("cm-comment-input") as HTMLInputElement;
    const body = input.value.trim();
    if (!body) return;
    const sentAt = Date.now();
    ownSentAt.add(sentAt);
    const { ok, status, data } = await apiJson(`/api/cards/${id}/comments`, "POST", {
      body,
      client_sent_at: sentAt,
    });
    if (ok) {
      input.value = "";
      await openCardModal(id);
      toast("Comment posted (live sync pushed).", "ok");
    } else if (status === 403) {
      toast("403 Forbidden: Viewers cannot comment.", "err");
    } else {
      toast(`Comment failed (${status}): ${data?.message || ""}`, "err");
    }
  });

  // Presence heartbeat
  void sendPresence();
  setInterval(() => {
    if (!document.hidden) void sendPresence();
  }, 10000);
  document.addEventListener("visibilitychange", () => {
    if (!document.hidden) void sendPresence();
  });
}

document.addEventListener("DOMContentLoaded", init);
window.addEventListener("kumi:live", handleLiveUpdate);
document.addEventListener("kumi:live", handleLiveUpdate);
if (document.readyState !== "loading") init();
