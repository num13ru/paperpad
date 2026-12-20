-- Load once from init.lua, retaining the returned handle until stop().
local M = {}

local function observe(id)
    local instances = hs.application.applicationsForBundleID(id) or {}
    local visible = false
    for _, app in ipairs(instances) do
        if app:isFrontmost() then return "focused" end
        if not app:isHidden() then visible = true end
    end
    if visible then return "background" end
    if #instances > 0 then return "hidden" end
    local path = hs.application.pathForBundleID(id)
    if path and path ~= "" then return "stopped" end
    return "missing"
end

local function dispatch(actions, request)
    local handler = actions[request.target]
    if request.op ~= "action" or type(handler) ~= "function" then
        return false, "unknown operation or action"
    end
    handler()
    return true
end

function M.start(actions, path)
    path = path or os.getenv("HOME") .. "/.paperspoon/deck.sock"
    local client, watcher, timer, debounce, generation, last
    local ids, states, seq = {}, {}, 0
    local stopped = false

    local function reset()
        generation = nil
        if watcher then watcher:stop(); watcher = nil end
        if debounce then debounce:stop(); debounce = nil end
        local old = client
        client = nil
        if old then old:disconnect() end
    end

    local function send(msg)
        msg.generation, msg.version = generation, 1
        client:write(hs.json.encode(msg) .. "\n")
    end

    local function reconcile()
        -- Recheck every subscribed bundle, including remaining instances after termination.
        for _, id in ipairs(ids) do
            local status = observe(id)
            if states[id] ~= status then
                states[id], seq = status, seq + 1
                send({type="app.state", seq=seq, bundle_id=id, status=status})
            end
        end
    end

    local function receive(data)
        assert(#data <= 262144)
        local m = hs.json.decode(data)
        assert(m.version == 1)
        if m.type == "subscribe" then
            assert(not generation)
            generation, ids, states, seq = m.generation, m.bundle_ids, {}, 1
            watcher = hs.application.watcher.new(function()
                if debounce then debounce:stop() end
                debounce = hs.timer.doAfter(0.08, reconcile)
            end):start()
            for _, id in ipairs(ids) do states[id] = observe(id) end
            -- hs.json encodes an empty Lua table as an array.
            send({type="snapshot", seq=seq, apps=next(states) and states or nil})
        elseif generation and m.generation == generation and m.type == "command" then
            local ok, accepted, reason = pcall(dispatch, actions, m)
            send({type="result", request_id=m.request_id, accepted=ok and accepted or false,
                reason=ok and (reason or "") or tostring(accepted)})
        elseif m.type ~= "heartbeat" or m.generation ~= generation then
            error("unexpected deck message")
        end
    end

    local function tick()
        if stopped then return end
        local now = hs.timer.secondsSinceEpoch()
        if client and client:connected() and now - last < 8 then
            if generation then send({type="heartbeat"}) end
            return
        end
        reset()
        local socket
        socket = hs.socket.new(function(data)
            if client ~= socket then return end
            last = hs.timer.secondsSinceEpoch()
            local ok, err = pcall(receive, data)
            if not ok then print("Deck: " .. tostring(err)); reset(); return end
            socket:read("\n")
        end)
        client, last = socket, now
        socket:connect(path, function()
            if client == socket then socket:read("\n") end
        end)
    end

    timer = hs.timer.doEvery(2, tick)
    tick()
    return {stop=function()
        stopped = true
        timer:stop()
        reset()
    end}
end

return M
