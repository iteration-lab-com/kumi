-- POST a line to a random seeded draft invoice: find the invoice, insert, recompute the total.
package.path = debug.getinfo(1, "S").source:match("@(.*/)") .. "?.lua;" .. package.path
require("common")
local headers = { ["content-type"] = "application/json", ["x-kumi-actor"] = os.getenv("ACTOR") or "1:user" }
local body = '{"description":"Load test line","quantity":2,"unit_price":1250}'
function request()
  return wrk.format("POST", "/invoices/" .. math.random(4, 10003) .. "/lines", headers, body)
end
