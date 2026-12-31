/** A whole number from min to max. */
export const inRange = (value: unknown, min: number, max: number): value is number =>
  Number.isInteger(value) && (value as number) >= min && (value as number) <= max;

/** Text of at most max characters. */
export const isText = (value: unknown, max: number): value is string => typeof value === "string" && [...value].length <= max;

export type Adjustment = { amount: number; note: string };
export type Row = { id: number; amount: number };
