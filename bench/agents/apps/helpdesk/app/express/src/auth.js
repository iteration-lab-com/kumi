const { unauthorized, forbidden } = require("./errors");

/** Reads the signed-in user from `x-kumi-actor: <user id>:<role>` as `req.actor`: `{ id, role, org_id }`. */
function requireActor(db) {
  const findOrg = db.prepare("SELECT org_id FROM users WHERE id = ?").pluck();
  return (req, res, next) => {
    const match = /^(\d+):(\w+)$/.exec(req.get("x-kumi-actor") ?? "");
    const org_id = match && findOrg.get(Number(match[1]));
    if (!org_id) throw unauthorized();
    req.actor = { id: Number(match[1]), role: match[2], org_id };
    next();
  };
}

/** Lets only these roles through: `router.post("/", requireRole("agent", "admin"), ...)`. */
const requireRole =
  (...roles) =>
  (req, res, next) => {
    if (!roles.includes(req.actor.role)) throw forbidden();
    next();
  };

module.exports = { requireActor, requireRole };
