return function(_, _, _, _, gameplay)
    local action = gameplay.actions[1].signal_beacon
    if not action or not action.pressed then
        return {}
    end

    local count = gameplay.integers["game/signal_count"] + 1
    return {}, { integers = { ["game/signal_count"] = count } }
end
