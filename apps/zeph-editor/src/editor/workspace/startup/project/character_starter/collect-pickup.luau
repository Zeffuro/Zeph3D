--!strict
--@property {"name":"trigger_id","label":"Pickup trigger","type":"entity","default":null}

type Settings = { trigger_id: string? }
type Gameplay = {
    triggers: {{ trigger: string, phase: string }},
}

local collected = false

return function(_tick: number, _actors: {{number}}, _speed: number, settings: Settings, gameplay: Gameplay?)
    if collected or not gameplay then
        return {}
    end
    for _, event in ipairs(gameplay.triggers) do
        if event.phase == "entered" and event.trigger == settings.trigger_id then
            collected = true
            return {}, { visible = false }
        end
    end
    return {}
end
