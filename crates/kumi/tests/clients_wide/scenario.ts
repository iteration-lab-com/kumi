// Lists, dates and large numbers through the generated TypeScript client.
//   bun scenario.ts <the address the server printed>
import { KumiClient } from "./client";
import type { ThingsAddInput, ThingsListOutput } from "./client";

declare const process: { argv: string[]; exit(code: number): never };

function check(what: string, ok: boolean, got?: unknown): void {
  if (!ok) {
    console.log("FAILED: " + what + (got === undefined ? "" : " · got " + JSON.stringify(got)));
    process.exit(1);
  }
  console.log("ok: " + what);
}

async function main(): Promise<void> {
  const client = new KumiClient({ baseUrl: process.argv[2] ?? usage() });

  // The types are the spec's: a list of texts, a date as text, an optional time.
  const input: ThingsAddInput = { name: "first", day: "2027-01-02", tags: ["x", "it's \"y\""], big: 5 };
  // @ts-expect-error tags are texts
  const wrong: ThingsAddInput = { name: "first", day: "2027-01-02", tags: [1], big: 5 };
  void wrong;

  const added = await client.thingsAdd(input);
  check("an action takes a list and a date", added.ok && added.value.id === 1, added);
  if (!added.ok) return;
  const tags: string[] = added.value.tags;
  check("a list comes back as an array", JSON.stringify(tags) === JSON.stringify(["x", "it's \"y\""]), tags);
  check("a date comes back as its text", added.value.day === "2027-01-02" && added.value.at === null, added.value);

  const withTime = await client.thingsAdd({ name: "second", day: "2027-01-03", tags: [], big: 7, at: "2027-01-03T10:00:00+02:00" });
  check("a time is kept in UTC", withTime.ok && withTime.value.at === "2027-01-03T08:00:00.000Z", withTime);

  const listed = await client.thingsList({ ids: [1, 2, 99], since: "2027-01-01" });
  check("a page takes a list in its query string", listed.ok && listed.value.things.length === 2, listed);
  if (!listed.ok) return;
  const out: ThingsListOutput = listed.value;
  const ids: number[] = out.ids;
  check("a list of numbers comes back", JSON.stringify(ids) === "[1,2]" && out.things[0]?.day === "2027-01-02", out);
  const none = await client.thingsList({ ids: [] });
  check("an empty list is sent as nothing", none.ok && none.value.things.length === 0, none);

  const bad = await client.thingsAdd({ name: "third", day: "2027-13-01", tags: [], big: 1 });
  check("a date that is not one is invalid", !bad.ok && bad.error === "invalid" && (bad.detail ?? "").startsWith("day: must be a date"), bad);

  // An int is 64 bits on the server; a number here is exact up to 2^53 - 1. The client checks.
  const edge = await client.thingsAdd({ name: "edge", day: "2027-01-04", tags: [], big: 9007199254740991 });
  check("the largest exact number goes through", edge.ok && edge.value.big === 9007199254740991, edge);
  const over = await client.thingsAdd({ name: "over", day: "2027-01-04", tags: [], big: 9007199254740992 });
  check("a number beyond it is not sent", !over.ok && over.error === "invalid" && over.status === 0 && (over.detail ?? "").startsWith("big: must be a whole number"), over);
  const half = await client.thingsList({ ids: [1.5] });
  check("nor is a fraction, in a list or a query", !half.ok && half.error === "invalid" && (half.detail ?? "").startsWith("ids: "), half);
  // The seed holds a row whose number is beyond 2^53: reading it fails instead of rounding.
  const huge = await client.thingsList({ ids: [1000] });
  check("a number too large to read is an error, not a rounded value", !huge.ok && huge.error === "unexpected" && huge.code === "decode-error" && huge.message.includes("things[0].big"), huge);

  console.log("typescript client: all steps passed");
}

main().catch((e) => {
  console.log("FAILED: " + String(e));
  process.exit(1);
});

/** The server's address is the one argument: a test server listens wherever the system puts it. */
function usage(): never {
  console.error("usage: bun scenario.ts <the address the server printed, as http://host:port>");
  process.exit(2);
}
