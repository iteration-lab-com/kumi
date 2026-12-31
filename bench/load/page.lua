-- GET /invoices/:id for a random seeded invoice, as JSON or HTML (ACCEPT).
package.path = debug.getinfo(1, "S").source:match("@(.*/)") .. "?.lua;" .. package.path
require("common")
local headers = { ["accept"] = os.getenv("ACCEPT") or "application/json", ["x-kumi-actor"] = os.getenv("ACTOR") or "1:user" }
function request()
  return wrk.format("GET", "/invoices/" .. math.random(4, 10003), headers)
end
