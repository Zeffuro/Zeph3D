--@property {"name":"recipe","type":"prefab","default":null}

local left, right, retired

local function patrol(root)
    return assert(assert(root:child(1)):component("showcase/patrol"))
end

return function(tick)
    if tick == 1 then
        left = assert(world.spawn(script.recipe, {x=-2,y=0,z=0}))
        right = assert(world.spawn(script.recipe, {x=2,y=0,z=0}))
        assert(left:child(1) == nil)
    elseif tick == 2 then
        local target = patrol(left)
        assert(target.speed == 1.5 and target.distance == 0)
        assert(left:child(2):component("showcase/patrol") == nil)
        target.speed = 6
        assert(target.speed == 6 and patrol(right).speed == 1.5)
    elseif tick == 4 then
        local target = patrol(left)
        assert(not target.enabled and patrol(right).enabled)
        assert(math.abs(target.distance - 0.2) < 0.00001)
        assert(math.abs(patrol(right).distance - 0.075) < 0.00001)
        retired = left:child(1)
        assert(world.despawn(left))
    elseif tick == 5 then
        assert(retired:component("showcase/patrol") == nil)
        left = assert(world.spawn(script.recipe, {x=-2,y=0,z=0}))
    elseif tick == 6 then
        local target = patrol(left)
        assert(target.enabled and target.speed == 1.5 and target.distance == 0)
        assert(left:child(1) ~= retired and retired:component("showcase/patrol") == nil)
    elseif tick == 8 then
        return {{1,8,0,0}}
    end
    return {}
end
