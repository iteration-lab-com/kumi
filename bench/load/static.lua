-- GET one fixed path without a caller. TARGET picks the path, CLOSE=1 asks for a new connection per request.
package.path = debug.getinfo(1, "S").source:match("@(.*/)") .. "?.lua;" .. package.path
require("common")
local target = os.getenv("TARGET") or "/static/app.css"
local headers = {}
if os.getenv("CLOSE") == "1" then headers["connection"] = "close" end
function request()
  return wrk.format("GET", target, headers)
end
