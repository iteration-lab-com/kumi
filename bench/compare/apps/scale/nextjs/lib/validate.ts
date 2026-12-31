export const MAX_NOTE = 200;

/** A whole number from min to max. */
export const inRange = (value: unknown, min: number, max: number): value is number =>
  Number.isInteger(value) && (value as number) >= min && (value as number) <= max;

/** Text of at most max characters. */
export const isText = (value: unknown, max: number): value is string => typeof value === "string" && [...value].length <= max;

/** The `id` of an address: a positive whole number, or null. */
export const rowId = (text: string) => (/^[1-9][0-9]*$/.test(text) ? Number(text) : null);

export type Adjustment = { amount: number; note: string };
export type Row = { id: number; amount: number };

/** The fields of a request's JSON body, whatever was sent. */
export async function fields(request: Request): Promise<Record<string, unknown>> {
  const body: unknown = await request.json().catch(() => null);
  return typeof body === "object" && body !== null ? (body as Record<string, unknown>) : {};
}
