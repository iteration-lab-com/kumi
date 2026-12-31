/** The signed-in account, read from `x-kumi-actor: <account id>:user`. */
export function requireActor(req, res, next) {
  const match = /^(\d+):/.exec(req.get("x-kumi-actor") || "");
  if (!match) return res.status(401).json({ error: "unauthorized", message: "Sign in to continue." });
  req.actorId = Number(match[1]);
  next();
}
