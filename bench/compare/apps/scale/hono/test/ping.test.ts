import { expect, test } from "bun:test";
import { setup } from "./helpers";

test("ping answers without a caller", async () => {
  const res = await setup().get("/ping");
  expect(res.status).toBe(200);
  expect(await res.text()).toBe('{"ok":true}');
});

test("a signed-out caller gets 401", async () => {
  const res = await setup().post("/g00/s000/1", null, { amount: 50, note: "a" });
  expect(res.status).toBe(401);
  expect(await res.json()).toMatchObject({ error: "unauthorized" });
});
