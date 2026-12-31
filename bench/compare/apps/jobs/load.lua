-- The load for the one endpoint of bench/compare/apps/jobs/SPEC.md that wrk drives. run.py calls it as
--   wrk -t4 -c64 -d20s --latency -s load.lua http://127.0.0.1:PORT -- report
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
  if endpoint == "report" then
    -- A report for every account of the seed in turn, each asked for by its owner.
    for id = 1, 1000 do
      requests[id] = wrk.format("POST", "/accounts/" .. id .. "/reports",
        { ["Content-Type"] = "application/json", ["Accept"] = "application/json", ["x-kumi-actor"] = id .. ":user" })
    end
  else
    error("unknown endpoint: " .. tostring(endpoint))
  end
  -- Spread the threads over the list (a prime step keeps them apart).
  next_request = (thread_index * 251) % #requests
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
