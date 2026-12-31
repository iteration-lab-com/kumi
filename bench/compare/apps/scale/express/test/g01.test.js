const assert = require("node:assert/strict");
const { test } = require("node:test");
const { setup } = require("../support/setup");

test("s003 adds and posts", async () => {
  const t = setup("INSERT INTO products (id, owner_id, amount, note) VALUES (1, 7, 100, 'x')");
  const res = await t.post("/g01/s003/1", 7, { amount: 50, note: "a" });
  assert.equal(res.status, 200);
  assert.equal(res.text, '{"id":1,"total":150,"entries":1}');
  assert.equal(t.value("SELECT amount FROM products WHERE id = 1"), 150);
});

test("s003 hides other owners", async () => {
  const t = setup("INSERT INTO products (id, owner_id, amount, note) VALUES (1, 8, 100, 'x')");
  const res = await t.post("/g01/s003/1", 7, { amount: 50, note: "a" });
  assert.equal(res.status, 404);
  assert.equal(res.body.error, "not_found");
});

test("s003 rejects a zero change", async () => {
  const t = setup("INSERT INTO products (id, owner_id, amount, note) VALUES (1, 7, 100, 'x')");
  const res = await t.post("/g01/s003/1", 7, { amount: 0, note: "a" });
  assert.equal(res.status, 422);
  assert.equal(res.body.error, "zero_amount");
});

test("s004 adds and posts", async () => {
  const t = setup("INSERT INTO orders (id, owner_id, amount, note) VALUES (1, 7, 100, 'x')");
  const res = await t.post("/g01/s004/1", 7, { amount: 50, note: "a" });
  assert.equal(res.status, 200);
  assert.equal(res.text, '{"id":1,"total":150,"entries":1}');
  assert.equal(t.value("SELECT amount FROM orders WHERE id = 1"), 150);
});

test("s004 hides other owners", async () => {
  const t = setup("INSERT INTO orders (id, owner_id, amount, note) VALUES (1, 8, 100, 'x')");
  const res = await t.post("/g01/s004/1", 7, { amount: 50, note: "a" });
  assert.equal(res.status, 404);
  assert.equal(res.body.error, "not_found");
});

test("s004 rejects a zero change", async () => {
  const t = setup("INSERT INTO orders (id, owner_id, amount, note) VALUES (1, 7, 100, 'x')");
  const res = await t.post("/g01/s004/1", 7, { amount: 0, note: "a" });
  assert.equal(res.status, 422);
  assert.equal(res.body.error, "zero_amount");
});

test("s005 adds and posts", async () => {
  const t = setup("INSERT INTO payments (id, owner_id, amount, note) VALUES (1, 7, 100, 'x')");
  const res = await t.post("/g01/s005/1", 7, { amount: 50, note: "a" });
  assert.equal(res.status, 200);
  assert.equal(res.text, '{"id":1,"total":150,"entries":1}');
  assert.equal(t.value("SELECT amount FROM payments WHERE id = 1"), 150);
});

test("s005 hides other owners", async () => {
  const t = setup("INSERT INTO payments (id, owner_id, amount, note) VALUES (1, 8, 100, 'x')");
  const res = await t.post("/g01/s005/1", 7, { amount: 50, note: "a" });
  assert.equal(res.status, 404);
  assert.equal(res.body.error, "not_found");
});

test("s005 rejects a zero change", async () => {
  const t = setup("INSERT INTO payments (id, owner_id, amount, note) VALUES (1, 7, 100, 'x')");
  const res = await t.post("/g01/s005/1", 7, { amount: 0, note: "a" });
  assert.equal(res.status, 422);
  assert.equal(res.body.error, "zero_amount");
});
