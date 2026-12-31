import type { NextRequest } from "next/server";
import { invalid, notFound, unauthorized, zeroAmount } from "@/lib/answers";
import { actorOf } from "@/lib/auth";
import { prepared } from "@/lib/db";
import { type Adjustment, type Row, MAX_NOTE, fields, inRange, isText, rowId } from "@/lib/validate";

const MIN_AMOUNT = -1000;
const MAX_AMOUNT = 100000; // bench-edit

const s000 = prepared((db) => {
  const row = db.prepare<[number, number], Row>("SELECT id, amount FROM invoices WHERE id = ? AND owner_id = ?");
  const setAmount = db.prepare<[number, number]>("UPDATE invoices SET amount = ? WHERE id = ?");
  const post = db.prepare<[number, number, string]>("INSERT INTO ledger (source, ref_id, amount, note) VALUES ('invoices', ?, ?, ?)");
  const entries = db.prepare<[number], number>("SELECT COUNT(*) FROM ledger WHERE source = 'invoices' AND ref_id = ?").pluck();
  return db.transaction((id: number, owner: number, input: Adjustment) => {
    const found = row.get(id, owner);
    if (!found) return null;
    const total = found.amount + input.amount;
    setAmount.run(total, found.id);
    post.run(found.id, input.amount, input.note);
    return { id: found.id, total, entries: entries.get(found.id)! };
  });
});

/** POST /g00/s000/:id: adjust a row in invoices and post the change to the ledger. */
export async function POST(request: NextRequest, ctx: RouteContext<"/g00/s000/[id]">) {
  const actor = actorOf(request.headers);
  if (actor === null) return unauthorized();
  const id = rowId((await ctx.params).id);
  if (id === null) return notFound();
  const { amount, note } = await fields(request);
  if (!inRange(amount, MIN_AMOUNT, MAX_AMOUNT)) return invalid(`amount: must be from ${MIN_AMOUNT} to ${MAX_AMOUNT}`);
  if (!isText(note, MAX_NOTE)) return invalid(`note: must be text of at most ${MAX_NOTE} characters`);
  if (amount === 0) return zeroAmount();
  const adjusted = s000().immediate(id, actor, { amount, note });
  return adjusted ? Response.json(adjusted) : notFound();
}
