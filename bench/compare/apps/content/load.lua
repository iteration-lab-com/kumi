-- The load for one page type of bench/compare/apps/content/SPEC.md. run.py calls it as
--   wrk -t4 -c64 -d20s --latency -s load.lua http://127.0.0.1:PORT -- <page type>
-- with <page type> one of: home, article, tag, search.
--
-- Every request is built once, before the run, so the generator does no string work while it
-- measures. Each thread starts at a different place in the list. The word lists are those of
-- gen_seed.py (a test compares them), and the addresses are the ones app.py's Site.addresses gives.

local ADJECTIVES = "Amber Brisk Calm Dusty Early Faint Gentle Hollow Idle Jagged Keen Late Mellow Narrow Open Plain Quiet Rough Still Tidy Upper Vivid Warm Xeric Young Zonal"
local NOUNS = "harbour meadow lantern orchard bridge compass garden ledger market mirror pencil quarry river saddle signal timber valley window anchor basket candle engine ferry"
local TAG_NAMES = "Architecture Bicycles Cartography Design Economics Farming Geology History Ideas Journeys Kitchens Language Music Navigation Oceans Photography Questions Railways Science Tools Urbanism Voyages Weather Xylography Yards Zoology Astronomy Books Climate Drawing Energy Forests Glass Housing Islands Jazz Knots Libraries Mountains Numbers"
local ARTICLES, PER_PAGE, PER_TAG = 2000, 20, 150

local function words(text)
  local list = {}
  for word in string.gmatch(text, "%S+") do
    list[#list + 1] = string.lower(word)
  end
  return list
end

local threads = {}

function setup(thread)
  thread:set("thread_index", #threads)
  table.insert(threads, thread)
end

local requests = {}
local next_request = 0

function init(args)
  local page_type = args[1]
  local html = { ["Accept"] = "text/html" }
  local adjectives, nouns, tags = words(ADJECTIVES), words(NOUNS), words(TAG_NAMES)
  local function add(path)
    requests[#requests + 1] = wrk.format("GET", path, html)
  end
  if page_type == "home" then
    for page = 1, math.ceil(ARTICLES / PER_PAGE) do
      add("/?page=" .. page)
    end
  elseif page_type == "article" then
    for n = 1, ARTICLES do
      add("/articles/" .. adjectives[n % #adjectives + 1] .. "-" .. nouns[n % #nouns + 1] .. "-notes-" .. n)
    end
  elseif page_type == "tag" then
    for _, tag in ipairs(tags) do
      for page = 1, math.ceil(PER_TAG / PER_PAGE) do
        add("/tags/" .. tag .. "?page=" .. page)
      end
    end
  elseif page_type == "search" then
    for _, adjective in ipairs(adjectives) do
      add("/search?q=" .. string.sub(adjective, 1, 3))
    end
  else
    error("unknown page type: " .. tostring(page_type))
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
