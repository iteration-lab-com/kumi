import { expect, test } from "bun:test";
import { json, setup } from "./helper";

const ids = async (res: Response | Promise<Response>) => (await json(res)).tickets.map((ticket: { id: number }) => ticket.id);

test("ping answers without a caller", async () => {
  const res = await setup().get("/ping", null);
  expect(res.status).toBe(200);
  expect(await res.text()).toBe('{"ok":true}');
});

test("agents list the organization's tickets, customers their own, newest first", async () => {
  const t = setup();
  const { tickets } = await json(t.get("/tickets", "2:agent"));
  expect(tickets.map((ticket: { id: number }) => ticket.id)).toEqual([3, 2, 1]);
  expect(tickets[1]).toEqual({ id: 2, subject: "Wrong amount", status: "open", priority: "low", customer_name: "Dora", assignee_name: null, created_at: 1790000002000 });
  expect(await ids(t.get("/tickets", "4:customer"))).toEqual([3, 1]);
  expect(await ids(t.get("/tickets?status=open&limit=1", "1:admin"))).toEqual([2]);
});

test("the list rejects bad filters and callers without a role here", async () => {
  const t = setup();
  for (const query of ["limit=0", "limit=101", "limit=x", "status=lost"]) expect((await t.get(`/tickets?${query}`, "2:agent")).status).toBe(422);
  expect((await t.get("/tickets", null)).status).toBe(401);
  expect((await t.get("/tickets", "2:auditor")).status).toBe(403);
});

test("a ticket has its replies in order, and internal notes only for agents", async () => {
  const t = setup();
  const { ticket, replies } = await json(t.get("/tickets/1", "3:agent"));
  expect(ticket.assignee_name).toBe("Grace");
  expect(replies.map((reply: { id: number; internal: boolean }) => [reply.id, reply.internal])).toEqual([[1, false], [2, true], [3, false]]);
  expect((await json(t.get("/tickets/1", "4:customer"))).replies.map((reply: { id: number }) => reply.id)).toEqual([1, 3]);
});

test("the ticket page escapes text and marks notes", async () => {
  const t = setup();
  const res = await t.get("/tickets/1", "2:agent", "text/html");
  expect(res.status).toBe(200);
  const page = await res.text();
  for (const part of ["Ticket #1: Cannot sign in", "Carl &lt;Ltd&gt;", "The page says &lt;no&gt;.", "Seen before.", "internal note"]) expect(page).toContain(part);
  expect(await (await t.get("/tickets/1", "4:customer", "text/html")).text()).not.toContain("Seen before.");
});

test("tickets of others are not found", async () => {
  const t = setup();
  for (const [path, actor] of [["/tickets/1", "5:customer"], ["/tickets/4", "2:agent"], ["/tickets/99", "2:agent"], ["/tickets/x", "2:agent"]] as const) {
    const res = await t.get(path, actor);
    expect(res.status).toBe(404);
    expect(await json(res)).toMatchObject({ error: "not_found" });
  }
});

test("a customer writes a ticket", async () => {
  const t = setup();
  const res = await t.post("/tickets", "4:customer", { subject: "  Late parcel ", body: " Still not here. " });
  expect(res.status).toBe(201);
  expect(await json(res)).toEqual({ id: 5, status: "open", priority: "normal" });
  expect(t.value("SELECT COUNT(*) FROM tickets WHERE id = 5 AND org_id = 1 AND customer_id = 4 AND assignee_id IS NULL AND subject = 'Late parcel' AND body = 'Still not here.' AND created_at = updated_at")).toBe(1);
});

test("a ticket needs a subject, a text and a known priority, and a customer", async () => {
  const t = setup();
  for (const body of [{ subject: " ", body: "x" }, { subject: "x" }, { subject: "x", body: "x", priority: "asap" }, { subject: 5, body: "x" }]) {
    expect((await t.post("/tickets", "4:customer", body)).status).toBe(422);
  }
  expect((await t.post("/tickets", "2:agent", { subject: "x", body: "x" })).status).toBe(403);
  expect(t.value("SELECT COUNT(*) FROM tickets")).toBe(4);
});

test("a reply is stored trimmed and moves updated_at", async () => {
  const t = setup();
  const res = await t.post("/tickets/1/replies", "4:customer", { body: "  It works. " });
  expect(res.status).toBe(201);
  expect(await json(res)).toEqual({ id: 4, ticket_id: 1, internal: false });
  expect(t.value("SELECT COUNT(*) FROM replies WHERE id = 4 AND author_id = 4 AND body = 'It works.' AND internal = 0")).toBe(1);
  expect(t.value("SELECT updated_at = (SELECT created_at FROM replies WHERE id = 4) FROM tickets WHERE id = 1")).toBe(1);
  expect((await json(t.post("/tickets/2/replies", "2:agent", { body: "Ask billing.", internal: true }))).internal).toBe(true);
});

test("refused replies change nothing", async () => {
  const t = setup();
  const refused = [
    ["/tickets/1/replies", "4:customer", { body: "x", internal: true }, 403],
    ["/tickets/1/replies", "5:customer", { body: "x" }, 404],
    ["/tickets/4/replies", "2:agent", { body: "x" }, 404],
    ["/tickets/3/replies", "4:customer", { body: "x" }, 409],
    ["/tickets/1/replies", "4:customer", { body: "  " }, 422],
    ["/tickets/1/replies", "4:customer", { body: "x", internal: "yes" }, 422],
  ] as const;
  for (const [path, actor, body, status] of refused) expect((await t.post(path, actor, body)).status).toBe(status);
  expect(t.value("SELECT COUNT(*) FROM replies")).toBe(3);
});
