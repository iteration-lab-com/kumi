-- The load for one endpoint of bench/compare/apps/invoices/SPEC.md. run.py calls it as
--   wrk -t4 -c64 -d20s --latency -s load.lua http://127.0.0.1:PORT -- <endpoint>
-- with <endpoint> one of: ping, invoice_json, invoice_html, list, add_line.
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
  local json = { ["Accept"] = "application/json", ["x-kumi-actor"] = "1:user" }
  if endpoint == "ping" then
    requests[1] = wrk.format("GET", "/ping", { ["Accept"] = "application/json" })
  elseif endpoint == "invoice_json" then
    for id = 1, 100 do
      requests[id] = wrk.format("GET", "/invoices/" .. id, json)
    end
  elseif endpoint == "invoice_html" then
    for id = 1, 100 do
      requests[id] = wrk.format("GET", "/invoices/" .. id, { ["Accept"] = "text/html", ["x-kumi-actor"] = "1:user" })
    end
  elseif endpoint == "list" then
    requests[1] = wrk.format("GET", "/invoices?limit=20", json)
  elseif endpoint == "add_line" then
    -- Every invoice in the seed, each as its owner: user u owns invoices (u-1)*100+1 .. u*100.
    local body = '{"description":"Line added under load","quantity":2,"unit_price":1250}'
    for id = 1, 10000 do
      local owner = math.floor((id - 1) / 100) + 1
      requests[id] = wrk.format("POST", "/invoices/" .. id .. "/lines",
        { ["Content-Type"] = "application/json", ["Accept"] = "application/json", ["x-kumi-actor"] = owner .. ":user" }, body)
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
