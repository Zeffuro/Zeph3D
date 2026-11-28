--!strict
--@property {"name":"trigger_id","label":"Trigger ID","type":"string","default":""}

type Settings = { trigger_id: string }
type GameplayValue = number | boolean | string
type Gameplay = {
    triggers: {{ trigger: string, phase: string }},
    values: { [string]: GameplayValue? },
}

local collected = false

return function(_tick: number, _actors: {{number}}, _speed: number, settings: Settings, gameplay: Gameplay?)
    if collected or not gameplay then
        return {}
    end
    local score = gameplay.values.score
    if type(score) ~= "number" then
        return {}
    end
    for _, event in ipairs(gameplay.triggers) do
        if event.phase == "entered" and event.trigger == settings.trigger_id then
            collected = true
            local values: { [string]: GameplayValue } = {}
            if type(gameplay.values.found_pickup) == "boolean" then
                values.found_pickup = true
            end
            if type(gameplay.values.course_tip) == "string" then
                values.course_tip = if score >= 2
                    then "ACTIVATE THE BEACON"
                    else "FIND THE OTHER PICKUP"
            end
            return {}, { values = values, visible = false }
        end
    end
    return {}
end
