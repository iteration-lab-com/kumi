/** The signed-in user, read from `x-kumi-actor: <user id>:user`, as `req.actor`. */
function requireActor(req, res, next) {
  const match = /^(\d+):/.exec(req.get("x-kumi-actor") ?? "");
  if (!match) return res.status(401).json({ error: "unauthorized", message: "Sign in to continue." });
  req.actor = Number(match[1]);
  next();
}

module.exports = { requireActor };
