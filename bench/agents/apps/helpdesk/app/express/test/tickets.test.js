const assert = require("node:assert/strict");
const { test } = require("node:test");
const { setup } = require("./helper");

const ids = (res) => res.body.tickets.map((ticket) => ticket.id);

test("ping answers without a caller", async () => {
  const res = await setup().get("/ping", null);
  assert.equal(res.status, 200);
  assert.equal(res.text, '{"ok":true}');
});

test("agents list the organization's tickets, customers their own, newest first", async () => {
  const t = setup();
  const res = await t.get("/tickets", "2:agent");
  assert.equal(res.status, 200);
  assert.deepEqual(ids(res), [3, 2, 1]);
  assert.deepEqual(res.body.tickets[1], { id: 2, subject: "Wrong amount", status: "open", priority: "low", customer_name: "Dora", assignee_name: null, created_at: 1790000002000 });
  assert.deepEqual(ids(await t.get("/tickets", "4:customer")), [3, 1]);
  assert.deepEqual(ids(await t.get("/tickets?status=open&limit=1", "1:admin")), [2]);
});

test("the list rejects bad filters and callers without a role here", async () => {
  const t = setup();
  for (const query of ["limit=0", "limit=101", "limit=x", "status=lost"]) assert.equal((await t.get(`/tickets?${query}`, "2:agent")).status, 422, query);
  assert.equal((await t.get("/tickets", null)).status, 401);
  assert.equal((await t.get("/tickets", "2:auditor")).status, 403);
});

test("a ticket has its replies in order, and internal notes only for agents", async () => {
  const t = setup();
  const res = await t.get("/tickets/1", "3:agent");
  assert.equal(res.status, 200);
  assert.equal(res.body.ticket.assignee_name, "Grace");
  assert.deepEqual(res.body.replies.map((reply) => [reply.id, reply.internal]), [[1, false], [2, true], [3, false]]);
  const own = await t.get("/tickets/1", "4:customer");
  assert.deepEqual(own.body.replies.map((reply) => reply.id), [1, 3]);
});

test("the ticket page escapes text and marks notes", async () => {
  const t = setup();
  const res = await t.get("/tickets/1", "2:agent", "text/html");
  assert.equal(res.status, 200);
  for (const part of ["Ticket #1: Cannot sign in", "Carl &lt;Ltd&gt;", "The page says &lt;no&gt;.", "Seen before.", "internal note"]) assert.ok(res.text.includes(part), part);
  assert.ok(!(await t.get("/tickets/1", "4:customer", "text/html")).text.includes("Seen before."));
});

test("tickets of others are not found", async () => {
  const t = setup();
  for (const [url, actor] of [["/tickets/1", "5:customer"], ["/tickets/4", "2:agent"], ["/tickets/99", "2:agent"], ["/tickets/x", "2:agent"]]) {
    const res = await t.get(url, actor);
    assert.equal(res.status, 404, url);
    assert.equal(res.body.error, "not_found");
  }
});

test("a customer writes a ticket", async () => {
  const t = setup();
  const res = await t.post("/tickets", "4:customer", { subject: "  Late parcel ", body: " Still not here. " });
  assert.equal(res.status, 201);
  assert.deepEqual(res.body, { id: 5, status: "open", priority: "normal" });
  assert.equal(t.value("SELECT COUNT(*) FROM tickets WHERE id = 5 AND org_id = 1 AND customer_id = 4 AND assignee_id IS NULL AND subject = 'Late parcel' AND body = 'Still not here.' AND created_at = updated_at"), 1);
});

test("a ticket needs a subject, a text and a known priority, and a customer", async () => {
  const t = setup();
  for (const body of [{ subject: " ", body: "x" }, { subject: "x" }, { subject: "x", body: "x", priority: "asap" }, { subject: 5, body: "x" }]) {
    assert.equal((await t.post("/tickets", "4:customer", body)).status, 422, JSON.stringify(body));
  }
  assert.equal((await t.post("/tickets", "2:agent", { subject: "x", body: "x" })).status, 403);
  assert.equal(t.value("SELECT COUNT(*) FROM tickets"), 4);
});

test("a reply is stored trimmed and moves updated_at", async () => {
  const t = setup();
  const res = await t.post("/tickets/1/replies", "4:customer", { body: "  It works. " });
  assert.equal(res.status, 201);
  assert.deepEqual(res.body, { id: 4, ticket_id: 1, internal: false });
  assert.equal(t.value("SELECT COUNT(*) FROM replies WHERE id = 4 AND author_id = 4 AND body = 'It works.' AND internal = 0"), 1);
  assert.equal(t.value("SELECT updated_at = (SELECT created_at FROM replies WHERE id = 4) FROM tickets WHERE id = 1"), 1);
  assert.equal((await t.post("/tickets/2/replies", "2:agent", { body: "Ask billing.", internal: true })).body.internal, true);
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
  ];
  for (const [url, actor, body, status] of refused) assert.equal((await t.post(url, actor, body)).status, status, `${url} ${actor}`);
  assert.equal(t.value("SELECT COUNT(*) FROM replies"), 3);
});
