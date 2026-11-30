local stageVariable = "game/quest_stage"
local completeVariable = "game/quest_complete"
local gearVariable = "game/quest_gear"

local function clearItem(items, id)
    local kept = {}
    for _, item in ipairs(items) do
        if item.id ~= id then
            kept[#kept + 1] = { id = item.id, label = item.label }
        end
    end
    return kept
end

return function(_, _, _, _, gameplay)
    local catalog = gameplay and gameplay.catalog
    local quest = catalog and catalog.quest("restore-relay")
    if not quest or #quest.stages == 0 then
        return {}
    end

    local values = gameplay.values
    local stageID = values[stageVariable]
    local completed = values[completeVariable]
    local gear = values[gearVariable]
    local atCamp = values.location == "camp"
    local stage, index
    for n, candidate in ipairs(quest.stages) do
        if candidate.id == stageID then
            stage, index = candidate, n
            break
        end
    end

    local writes = {}
    for _, event in ipairs(gameplay.ui_events) do
        if event.kind ~= "activated" or completed then
            continue
        end
        if event.name == "accept" and atCamp and stageID == "" then
            stage = quest.stages[1]
            stageID = stage.id
            writes[stageVariable] = stageID
            writes.notice = ""
            break
        end
        if event.name == "install-fuse" and not atCamp and (not stage or stage.signal ~= event.name) then
            writes.notice = "Collect the spare fuse at camp first."
            break
        end
        if not stage or event.name ~= stage.signal then
            continue
        end
        local correctLocation = if event.name == "install-fuse" then not atCamp else atCamp
        if not correctLocation then
            continue
        end
        if stage.required_item then
            local found = false
            for _, item in ipairs(gear) do
                if item.id == stage.required_item then
                    found = true
                    break
                end
            end
            if not found then
                writes.notice = "This stage needs its required item."
                break
            end
        end
        if event.name == "collect-fuse" then
            local item = quest.required_item and catalog.item(quest.required_item)
            if not item then
                writes.notice = "This quest has no spare fuse assigned."
                break
            end
            local packed = clearItem(gear, item.id)
            packed[#packed + 1] = { id = item.id, label = item.name }
            writes[gearVariable] = packed
        elseif event.name == "install-fuse" then
            writes[gearVariable] = clearItem(gear, stage.required_item)
        end

        stage = quest.stages[index + 1]
        if stage then
            stageID = stage.id
            writes[stageVariable] = stageID
        else
            completed = true
            writes[completeVariable] = true
        end
        writes.notice = ""
        break
    end

    local objective = if completed then "Repair complete."
        elseif stage then stage.objective
        elseif stageID == "" then "Accept the repair job at camp."
        else "This save refers to a stage outside the catalog."
    local status = if completed then "Complete" elseif stage then "In progress" else "Available"
    if values["game/quest_title"] ~= quest.title then writes["game/quest_title"] = quest.title end
    if values.objective ~= objective then writes.objective = objective end
    if values["game/quest_status"] ~= status then writes["game/quest_status"] = status end

    local visibility = {
        accept = atCamp and stageID == "" and not completed,
        collect = atCamp and stage ~= nil and stage.signal == "collect-fuse" and not completed,
        install = not atCamp and not completed,
        report = atCamp and stage ~= nil and stage.signal == "report-repair" and not completed,
        ["travel-ridge"] = atCamp,
        ["travel-camp"] = not atCamp,
    }
    local ui = {}
    for name, visible in pairs(visibility) do
        if gameplay.ui[name].visible ~= visible then
            ui[name] = { visible = visible }
        end
    end
    if next(writes) == nil and next(ui) == nil then
        return {}
    end
    return {}, { values = writes, ui = ui }
end
