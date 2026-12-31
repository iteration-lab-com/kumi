-- Sends one request of one endpoint of an app and stops: run.py uses it to ask every endpoint
-- once before it reads the server's memory a second time. Called from the app's folder as
--   wrk -t1 -c1 -d3s -s ../../one.lua http://127.0.0.1:PORT -- <endpoint>
-- so that the request is the first one the app's own load.lua would send.
dofile("load.lua")

function response()
  wrk.thread:stop()
end

function done()
end
