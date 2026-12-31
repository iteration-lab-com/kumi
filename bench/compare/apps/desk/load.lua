-- The load for one endpoint of bench/compare/apps/desk/SPEC.md. run.py calls it as
--   wrk -t4 -c64 -d20s --latency -s load.lua http://127.0.0.1:PORT -- <endpoint>
-- with <endpoint> one of: inbox_html, ticket_html, search_html, add_reply.

local threads = {}

function setup(thread)
  thread:set("thread_index", #threads)
  table.insert(threads, thread)
end

local requests = {}
local next_request = 0

local prefixes = {
  "billing", "card", "domain", "export", "invoice", "login",
  "migration", "permission", "quota", "refund", "report", "search",
  "session", "sync", "token", "upload", "webhook", "workspace",
}

function init(args)
  local endpoint = args[1]
  local agent_html = { ["Accept"] = "text/html", ["x-kumi-actor"] = "451:agent" }
  if endpoint == "inbox_html" then
    requests[1] = wrk.format("GET", "/tickets?status=open&limit=20", agent_html)
    requests[2] = wrk.format("GET", "/tickets?status=closed&limit=20", agent_html)
    requests[3] = wrk.format("GET", "/tickets?limit=20", agent_html)
  elseif endpoint == "ticket_html" then
    for id = 1, 200 do
      requests[id] = wrk.format("GET", "/tickets/" .. id, agent_html)
    end
  elseif endpoint == "search_html" then
    for i, q in ipairs(prefixes) do
      requests[i] = wrk.format("GET", "/search?q=" .. q, agent_html)
    end
  elseif endpoint == "add_reply" then
    -- Only open tickets (id % 5 ~= 0), cycling across 8,000 open tickets as agent 451.
    local body = '{"body":"Follow-up reply posted under load."}'
    local headers = {
      ["Content-Type"] = "application/json",
      ["Accept"] = "application/json",
      ["x-kumi-actor"] = "451:agent",
    }
    local idx = 0
    for id = 1, 10000 do
      if id % 5 ~= 0 then
        idx = idx + 1
        requests[idx] = wrk.format("POST", "/tickets/" .. id .. "/replies", headers, body)
      end
    end
  else
    error("unknown endpoint: " .. tostring(endpoint))
  end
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
