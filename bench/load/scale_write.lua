-- The generated 300-script app: POST to a random one of its routes and a random seeded row.
package.path = debug.getinfo(1, "S").source:match("@(.*/)") .. "?.lua;" .. package.path
require("common")
local headers = { ["content-type"] = "application/json", ["x-kumi-actor"] = os.getenv("ACTOR") or "1:user" }
local body = '{"amount":5,"note":"load"}'
function request()
  local n = math.random(0, 299)
  return wrk.format("POST", string.format("/g%02d/s%03d/%d", math.floor(n / 25), n, math.random(1, 2000)), headers, body)
end
