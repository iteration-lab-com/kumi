import { beforeEach, expect, test } from "vitest";
import { GET } from "@/app/health/route";
import { open, useDb } from "@/lib/db";

beforeEach(() => useDb(open(":memory:")));

test("GET /health answers 200", async () => {
  const response = GET();
  expect(response.status).toBe(200);
  expect(await response.json()).toEqual({ ok: true });
});
