--!strict
--@property {"name":"signal_pad","label":"Signal pad","type":"entity","default":null}
--@property {"name":"status_variable","label":"State text variable","type":"string","default":""}
--@property {"name":"seen_variable","label":"Visited toggle variable","type":"string","default":""}
--@property {"name":"patrol_span","label":"Patrol distance","type":"number_slider","default":0.6,"min":0,"max":2}
--@property {"name":"investigate_offset","label":"Investigation offset","type":"vector3","default":[0,0,0.8]}
--@property {"name":"investigate_ticks","label":"Investigation ticks","type":"integer_slider","default":48,"min":1,"max":180}
--@property {"name":"alert_ticks","label":"Alert ticks","type":"integer_slider","default":180,"min":1,"max":600}

type State = "Patrol" | "Investigate" | "Alert"
type Settings = {
    signal_pad: string?,
    status_variable: string,
    seen_variable: string,
    patrol_span: number,
    investigate_offset: { x: number, y: number, z: number },
    investigate_ticks: number,
    alert_ticks: number,
}

local state: State = "Patrol"
local deadline = 0
local home: { x: number, y: number, z: number }? = nil

local update: ZephGameplayUpdate<Settings> = function(tick, actors, speed, settings, gameplay)
    local actor = actors[1]
    local start = home or { x = actor.x, y = actor.y, z = actor.z }
    home = start

    local previous = state
    if state == "Patrol" and gameplay and settings.signal_pad then
        for _, event in ipairs(gameplay.triggers) do
            if event.trigger == settings.signal_pad and event.phase == "entered" then
                state = "Investigate"
                deadline = tick + settings.investigate_ticks
                break
            end
        end
    elseif state == "Investigate" and tick >= deadline then
        state = "Alert"
        deadline = tick + settings.alert_ticks
    elseif state == "Alert" and tick >= deadline then
        state = "Patrol"
    end

    local moves = {}
    if state ~= "Alert" then
        local x = start.x
        local y = start.y
        local z = start.z
        if state == "Investigate" then
            x += settings.investigate_offset.x
            y += settings.investigate_offset.y
            z += settings.investigate_offset.z
        else
            x += settings.patrol_span * math.sin(tick / 24)
        end
        local dx, dy, dz = x - actor.x, y - actor.y, z - actor.z
        local distance = math.sqrt(dx * dx + dy * dy + dz * dz)
        if distance > 0.0001 then
            local step = math.min(1, speed / (60 * distance))
            moves = {{ actor.id, actor.x + dx * step, actor.y + dy * step, actor.z + dz * step }}
        end
    end

    if state == previous or not gameplay then
        return moves
    end
    local values: { [string]: string | boolean } = {}
    if settings.status_variable ~= "" then
        values[settings.status_variable] = state
    end
    if state == "Alert" and settings.seen_variable ~= "" then
        values[settings.seen_variable] = true
    end
    return moves, { values = values }
end

return update
