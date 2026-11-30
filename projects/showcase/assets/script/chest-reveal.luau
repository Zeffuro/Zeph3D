--@property {"name":"look_at","label":"Reveal target","type":"entity","default":null}

local hidden = false
local update: ZephGameplayUpdate<{ look_at: string? }> = function(_, _, _, properties, gameplay)
    local camera = gameplay and gameplay.camera
    if not camera then
        return {}
    end
    local interact = gameplay.actions[1].interact
    if camera.can_request and interact and interact.pressed then
        if camera.active then
            if camera.scripted then
                return {}, { camera = { action = "return" } }
            end
        else
            hidden = true
            return {}, { visible = true, camera = {
                action = "play", view = "chest-wide", face = properties.look_at,
                hold_ticks = 72, return_ticks = 48,
            } }
        end
    end
    if not hidden then
        hidden = true
        return {}, { visible = false }
    end
    return {}
end

return update
