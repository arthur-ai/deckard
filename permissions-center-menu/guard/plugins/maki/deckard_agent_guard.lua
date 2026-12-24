-- deckard agent-guard (installed by Deckard; remove it from Deckard's Agents page)
-- Asks Deckard's guard script about every tool call before Maki runs it.
local PYTHON = "__PYTHON__"
local HOOK = "__HOOK__"

-- Maki jobs have no stdin, so the call travels in environment variables (each
-- under Linux's 128 KB limit) and this shim passes it to the guard on stdin.
local SHIM = [[
import os, subprocess, sys
n = int(os.environ.pop("DECKARD_CALL_PARTS"))
call = b"".join(os.environb.pop(b"DECKARD_CALL_%d" % i) for i in range(1, n + 1))
done = subprocess.run([sys.executable, "-I", sys.argv[1], "--agent", "maki"], input=call, timeout=9)
sys.exit(done.returncode)
]]
local PART = 100000

local function blocked(why)
  return { decision = "deny", reason = "Deckard's guard " .. why .. ", so this was blocked." }
end

local function ask_guard(call, wait_ms)
  local json = maki.json.encode(call)
  if not json then return blocked("could not read this call") end

  local env, count, from = {}, 0, 1
  while from <= #json do
    local to = math.min(from + PART - 1, #json)
    -- Do not cut a UTF-8 character in half.
    while to < #json and json:byte(to + 1) >= 128 and json:byte(to + 1) < 192 do to = to - 1 end
    count = count + 1
    env["DECKARD_CALL_" .. count] = json:sub(from, to)
    from = to + 1
  end
  env.DECKARD_CALL_PARTS = tostring(count)

  local job = maki.fn.jobstart({ PYTHON, "-I", "-c", SHIM, HOOK }, { env = env, tail = 1024 })
  if not job then return blocked("could not start") end
  local done = maki.fn.jobwait(job, wait_ms)
  if not done then
    maki.fn.jobstop(job)
    return blocked("timed out")
  end
  if done.exit_code ~= 0 then return blocked("failed") end
  local read, answer = pcall(maki.json.decode, done.stdout)
  if not read or type(answer) ~= "table" then return blocked("gave no clear answer") end
  if answer.decision ~= "allow" and answer.decision ~= "ask" and answer.decision ~= "deny" then
    return blocked("gave no clear answer")
  end
  return answer
end

maki.api.set_slot("tool.*.input", function(prev, input, ctx)
  -- Let the other plugins go first, so the guard judges the call that will run.
  -- Maki skips a layer that throws or overruns, so neither may happen here.
  local passed, value, stop = pcall(prev, input, ctx)
  if not passed then return nil, blocked("could not see the final call").reason end
  if type(stop) == "string" then return nil, stop end

  local wait_ms = math.min(10000, (ctx.deadline_ms or 60000) - 1000)
  local ran, answer = pcall(function()
    if wait_ms <= 0 then return blocked("had no time to check") end
    return ask_guard({
      tool_name = ctx.tool,
      tool_input = type(value) == "table" and value or input,
      cwd = maki.uv.cwd(),
      session_id = ctx.session_id or "",
    }, wait_ms)
  end)
  if not ran then answer = blocked("failed") end

  local reason = type(answer.reason) == "string" and answer.reason ~= "" and answer.reason
    or "Blocked by a Deckard policy."
  if answer.decision == "allow" then return value, stop end
  if answer.decision == "ask" then return value, { ask = reason } end
  return nil, reason
end)
