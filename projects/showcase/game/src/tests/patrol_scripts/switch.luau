--@property {"name":"target","type":"entity","default":null}
--@property {"name":"alias","type":"entity","default":null}
--@property {"name":"marker","type":"entity","default":null}
--@property {"name":"unset","type":"entity","default":null}

local target = entities.target
local kind = "showcase/patrol"

return function(tick)
    local patrol = assert(target:component(kind))
    assert(target == entities.alias and patrol == entities.alias:component(kind))
    assert(entities.unset == nil and entities.legacy == nil)
    assert(entities.marker:component(kind) == nil)
    assert(math.abs(patrol.distance - (target.transform.translation.x + 1)) < .000001)
    if tick == 3 then
        patrol.enabled = false
        patrol.speed = 3
        assert(entities.alias:component(kind).enabled == false)
    elseif tick == 6 then
        assert(not patrol.enabled and patrol.speed == 3 and patrol.distance > 0)
        patrol.enabled = true
    elseif tick == 8 then
        patrol.enabled = false
        patrol.speed = 7
        patrol.range = 4
        -- REJECT
    end
    return {}
end
