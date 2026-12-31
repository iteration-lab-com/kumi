const MAX_QUERY_LENGTH = 40; // bench-edit

/** `q` as the search uses it: trimmed of spaces, in lower case. null when it is not 1 to 40 letters, digits and spaces. */
export function searchQuery(raw: string | null | undefined): string | null {
  const q = (raw ?? "").replace(/^ +| +$/g, "").toLowerCase();
  return q.length >= 1 && q.length <= MAX_QUERY_LENGTH && /^[a-z0-9 ]+$/.test(q) ? q : null;
}
