const assert = require("node:assert/strict");
const { test } = require("node:test");
const { setup } = require("../support/setup");

test("ping answers without a caller", async () => {
  const res = await setup().get("/ping");
  assert.equal(res.status, 200);
  assert.equal(res.text, '{"ok":true}');
});

test("a signed-out caller gets 401", async () => {
  const res = await setup().post("/g00/s000/1", null, { amount: 50, note: "a" });
  assert.equal(res.status, 401);
  assert.equal(res.body.error, "unauthorized");
});
