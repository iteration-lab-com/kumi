-- The load for one endpoint of bench/compare/apps/board/SPEC.md, with nobody watching. run.py calls it as
--   wrk -t4 -c64 -d20s --latency -s load.lua http://127.0.0.1:PORT -- <endpoint>
-- with <endpoint> one of: board_html, board_json, update.
--
-- Every request is built once, before the run, so the generator does no string work
-- while it measures. Each thread starts at a different place in the list.

local threads = {}

function setup(thread)
  thread:set("thread_index", #threads)
  table.insert(threads, thread)
end

local requests = {}
local next_request = 0

function init(args)
  local endpoint = args[1]
  if endpoint == "board_html" or endpoint == "board_json" then
    local accept = endpoint == "board_html" and "text/html" or "application/json"
    for board = 1, 100 do
      requests[board] = wrk.format("GET", "/boards/" .. board, { ["Accept"] = accept, ["x-kumi-actor"] = "1:user" })
    end
  elseif endpoint == "update" then
    -- Round r sets task k of every board, board after board, to the status after the one it had:
    -- the seed gives task k the status k mod 3.
    local statuses = { "todo", "doing", "done" }
    local headers = { ["Content-Type"] = "application/json", ["Accept"] = "application/json", ["x-kumi-actor"] = "1:user" }
    for round = 1, 3 do
      for k = 0, 59 do
        local body = '{"status":"' .. statuses[(k + round) % 3 + 1] .. '"}'
        for board = 1, 100 do
          table.insert(requests, wrk.format("POST", "/boards/" .. board .. "/tasks/" .. ((board - 1) * 60 + 1 + k), headers, body))
        end
      end
    end
  else
    error("unknown endpoint: " .. tostring(endpoint))
  end
  -- Spread the threads over the list (a prime step keeps them apart on short lists too).
  next_request = (thread_index * 2503) % #requests
end

function request()
  next_request = next_request % #requests + 1
  return requests[next_request]
end

function done(summary, latency, _)
  local e = summary.errors
  io.write(string.format(
    'RESULT {"requests":%d,"duration_us":%d,"bytes":%d,"errors":{"connect":%d,"read":%d,"write":%d,"status":%d,"timeout":%d},' ..
    '"latency_us":{"mean":%.1f,"p50":%d,"p90":%d,"p99":%d,"p999":%d,"max":%d}}\n',
    summary.requests, summary.duration, summary.bytes, e.connect, e.read, e.write, e.status, e.timeout,
    latency.mean, latency:percentile(50), latency:percentile(90), latency:percentile(99), latency:percentile(99.9), latency.max))
end
