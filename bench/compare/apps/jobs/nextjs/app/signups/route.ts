import type { NextRequest } from "next/server";
import WelcomeJob from "@/jobs/welcome-job";
import { invalid, taken } from "@/lib/answers";
import { nowMs, writeTransaction } from "@/lib/db";
import { inTransaction } from "@/lib/queue";

const MAX_EMAIL = 200; // bench-edit
const MAX_NAME = 100;

/** The email trimmed and in lower case and the name trimmed, or the reason they are refused. */
function checked(body: unknown): { email: string; name: string } | { refused: string } {
  const { email: givenEmail, name: givenName } = (typeof body === "object" && body !== null ? body : {}) as Record<string, unknown>;
  if (typeof givenEmail !== "string" || typeof givenName !== "string") return { refused: "email and name must be text" };
  const email = givenEmail.trim().toLowerCase();
  const name = givenName.trim();
  const parts = email.split("@");
  if (email.length < 3 || email.length > MAX_EMAIL) return { refused: `email: must be 3 to ${MAX_EMAIL} characters` };
  if (parts.length !== 2 || !parts[0] || !parts[1]) return { refused: "email: must contain exactly one @ with text on both sides" };
  if (name.length < 1 || name.length > MAX_NAME) return { refused: `name: must be 1 to ${MAX_NAME} characters` };
  return { email, name };
}

/** Store the account and queue its welcome mail, in one transaction. */
export async function POST(request: NextRequest) {
  const account = checked(await request.json().catch(() => null));
  if ("refused" in account) return invalid(account.refused);
  const id = await writeTransaction(async (trx) => {
    if (await trx("accounts").where({ email: account.email }).first("id")) return null;
    const now = nowMs();
    const [accountId] = await trx("accounts").insert({ ...account, created_ms: now, last_seen_ms: now, welcomed: 0, dormant: 0 });
    await WelcomeJob.dispatch({ accountId }).with(inTransaction(trx));
    return accountId;
  });
  return id === null ? taken() : Response.json({ id });
}
