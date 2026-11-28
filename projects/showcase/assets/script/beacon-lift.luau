--!strict
--@property {"name":"cycle_rate","label":"Cycle rate","default":1,"min":0.1,"max":5}
--@property {"name":"reverse","label":"Reverse movement","default":false}

type Settings = { cycle_rate: number, reverse: boolean }

return function(tick: number, actors: {{number}}, speed: number, settings: Settings)
    local actor = actors[1]
    local direction = if settings.reverse then -speed else speed
    local rate = settings.cycle_rate
    local lift = direction * (math.sin(tick * rate / 60) - math.sin((tick - 1) * rate / 60))
    return {{actor[1], actor[2], actor[3] + lift, actor[4]}}
end
