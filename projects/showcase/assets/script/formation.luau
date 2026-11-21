return function(tick, actors)
    local commands = {}
    for index, actor in ipairs(actors) do
        local id = actor[1]
        local phase = (id - 1) * 2 * math.pi / 3
        local angle = tick / 60 * (0.95 + id * 0.12) + phase
        commands[index] = {
            id,
            1.35 * math.cos(angle),
            0.46 + 0.20 * math.sin(2 * angle + phase),
            0.90 * math.sin(angle),
        }
    end
    return commands
end
