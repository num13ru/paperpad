-- Load once from init.lua, retaining the returned handle until stop().
local M = {}

local function observe(id)
    local instances = hs.application.applicationsForBundleID(id) or {}
    local front = hs.application.frontmostApplication()
    local visible = false
    for _, app in ipairs(instances) do
        if front and app:pid() == front:pid() then return "focused" end
        if not app:isHidden() then visible = true end
    end
    if visible then return "background" end
    if #instances > 0 then return "hidden" end
    local path = hs.application.pathForBundleID(id)
    if path and path ~= "" then return "stopped" end
    return "missing"
end

local function metadata(id, cache)
    local info = hs.application.infoForBundleID(id) or {}
    local result = {name=hs.application.nameForBundleID(id)}
    local resource = hs.hash.SHA256(id .. ":" .. tostring(info.CFBundleVersion))
    local file = cache .. resource .. ".png"
    if hs.fs.attributes(file, "mode") == "file" then
        result.icon = resource
    else
        local image = hs.image.imageFromAppBundle(id)
        if image and image:copy():size({w=256, h=256}, false):saveToFile(file) then
            result.icon = resource
        end
    end
    return result
end

local MUTE = "audio.output_muted"
local VOLUME = "audio.output_volume"

local function output(volume)
    local device = hs.audiodevice.defaultOutputDevice()
    if not device then return {state="unknown"} end
    local muted = device:outputMuted()
    local level = volume and device:outputVolume() or nil
    if level and level >= 0 and level <= 100 then
        level = math.floor(level + 0.5)
    else
        level = nil
    end
    if muted == nil and level == nil then return {state="unsupported"}, device end
    return {state="known", uid=device:uid(), muted=muted, volume=level}, device
end

local function dispatch(actions, request, states, audio, volume)
    local id = request.target
    if volume and request.op == "set_volume" and id == VOLUME then
        local current, device = output(true)
        local desired = request.desired
        if current.volume == nil or current.uid ~= request.uid or current.volume ~= request.observed
            or type(desired) ~= "number" or desired < 0 or desired > 100 or desired % 1 ~= 0 then
            return false, "invalid volume or output changed"
        end
        return device:setOutputVolume(desired), "output volume"
    end
    if audio and request.op == "set_mute" and id == MUTE then
        local current, device = output()
        if current.state ~= "known" or current.uid ~= request.uid or
            type(request.desired) ~= "boolean" or current.muted == request.desired then
            return false, "output or mute state changed"
        end
        return device:setOutputMuted(request.desired), "output mute"
    end
    if request.op == "activate" or request.op == "hide" then
        if not states[id] then return false, "not subscribed" end
        if observe(id) == "missing" then return false, "application not installed" end
        if request.op == "hide" then
            local front = hs.application.frontmostApplication()
            if not front or front:bundleID() ~= id then return false, "focus changed" end
            if not front:hide() then
                if not hs.accessibilityState() then
                    return false, "hide failed, Hammerspoon Accessibility access is off"
                end
                return false, "hide failed"
            end
        elseif not hs.application.launchOrFocusByBundleID(id) then
            return false, "could not launch or focus"
        end
        return true
    end
    local handler = actions[request.target]
    if request.op ~= "action" or type(handler) ~= "function" then
        return false, "unknown operation or action"
    end
    handler()
    return true
end

function M.start(actions, path)
    path = path or os.getenv("HOME") .. "/.paperspoon/deck.sock"
    local cache = assert(path:match("^(.*/)")) .. "icons/"
    local client, watcher, timer, debounce, generation, last
    local ids, states, seq = {}, {}, 0
    local stopped = false
    local audio, volume, watched, ownsGlobal, previous

    local function unwatch()
        if watched then watched:watcherStop(); watched = nil end
    end

    local function reset()
        unwatch()
        if ownsGlobal then
            hs.audiodevice.watcher.stop()
            hs.audiodevice.watcher.setCallback(nil)
        end
        ownsGlobal, audio, volume, previous = nil, nil, nil, nil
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

    local function sample(force)
        if not audio then return end
        local value, device = output(volume)
        if watched and (not device or device:uid() ~= watched:uid()) then unwatch() end
        if device and not watched and not device:watcherIsRunning() then
            watched = device
            device:watcherCallback(function()
                if watched == device then sample(false) end
            end):watcherStart()
        end
        if previous and (force or value.state ~= previous.state or
            value.uid ~= previous.uid or value.muted ~= previous.muted or value.volume ~= previous.volume) then
            seq = seq + 1
            send({type="toggle.state", seq=seq, audio=value})
        end
        previous = value
        return value
    end

    local function reconcile(force)
        sample(force == MUTE or force == VOLUME)
        -- Recheck every subscribed bundle, including remaining instances after termination.
        for _, id in ipairs(ids) do
            local status = observe(id)
            if states[id] ~= status or id == force then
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
            for _, cap in ipairs(m.capabilities or {}) do
                if cap == MUTE then audio = true end
                if cap == VOLUME then volume = true end
            end
            -- Never replace an active global callback. Heartbeats also sample the output.
            if audio and not hs.audiodevice.watcher.isRunning() then
                ownsGlobal = true
                hs.audiodevice.watcher.setCallback(function() sample(false) end)
                hs.audiodevice.watcher.start()
            end
            watcher = hs.application.watcher.new(function()
                if debounce then debounce:stop() end
                debounce = hs.timer.doAfter(0.08, reconcile)
            end):start()
            local details = {}
            for _, id in ipairs(ids) do
                states[id] = observe(id)
                if states[id] ~= "missing" then
                    local ok, entry = pcall(metadata, id, cache)
                    if ok and next(entry) then details[id] = entry end
                end
            end
            -- hs.json encodes an empty Lua table as an array.
            send({type="snapshot", seq=seq, apps=next(states) and states or nil,
                capabilities=audio and (volume and {MUTE, VOLUME} or {MUTE}) or nil, audio=sample(false),
                metadata=next(details) and details or nil})
        elseif generation and m.generation == generation and m.type == "inspect" then
            reconcile(m.target)
        elseif generation and m.generation == generation and m.type == "command" then
            local ok, accepted, reason = pcall(dispatch, actions, m, states, audio, volume)
            send({type="result", request_id=m.request_id, accepted=ok and accepted or false,
                reason=ok and (reason or "") or tostring(accepted)})
            reconcile()
        elseif m.type ~= "heartbeat" or m.generation ~= generation then
            error("unexpected deck message")
        end
    end

    local function tick()
        if stopped then return end
        local now = hs.timer.secondsSinceEpoch()
        if client and client:connected() and now - last < 8 then
            if generation then sample(false); send({type="heartbeat"}) end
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
