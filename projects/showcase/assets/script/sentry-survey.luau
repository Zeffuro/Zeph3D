--!strict
--@property {"name":"exit_pad","label":"Exit pad","type":"entity","default":null}

local update: ZephGameplayUpdate<{ exit_pad: string? }> = function(_, _, _, settings, gameplay)
    if not gameplay or gameplay.values.objective == "Survey complete" then
        return {}
    end
    if gameplay.values.west_seen ~= true or gameplay.values.east_seen ~= true then
        return {}
    end

    local next_objective: string? = nil
    if gameplay.values.objective == "Visit both signal pads" then
        next_objective = "Both sentries alerted. Reach the exit."
    end
    for _, event in ipairs(gameplay.triggers) do
        if event.trigger == settings.exit_pad and event.phase == "entered" then
            next_objective = "Survey complete"
            break
        end
    end
    if not next_objective then
        return {}
    end
    local values: { [string]: ZephGameplayValue } = { objective = next_objective }
    return {}, { values = values }
end

return update
