/** The signed-in user, read from `x-kumi-actor: <user id>:user`; null when nobody is signed in. */
export function actorOf(headers: Headers): number | null {
  const match = /^(\d+):/.exec(headers.get("x-kumi-actor") ?? "");
  return match ? Number(match[1]) : null;
}
