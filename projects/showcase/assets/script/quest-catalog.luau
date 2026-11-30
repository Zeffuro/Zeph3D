return function(_, _, _, _, gameplay)
    local catalog = gameplay and gameplay.catalog
    if not catalog then
        return {}
    end
    local current = gameplay.values["game/current_dialogue"]
    local reply = gameplay.values["game/dialogue_reply"]
    if current ~= "" and reply == "" then
        return {}
    end
    local quest = catalog.quest("restore-relay")
    if not quest then
        return {}
    end
    local gear = quest.required_item and catalog.item(quest.required_item)
    local line_id = if current == "" then quest.dialogue else current
    local line = line_id and catalog.dialogue(line_id)
    if line and reply ~= "" then
        for _, choice in ipairs(line.choices) do
            if choice.id == reply then
                line_id = choice.next
                line = catalog.dialogue(line_id)
                break
            end
        end
    end
    local next_line = line and line.next and catalog.dialogue(line.next)
    local choices = {}
    if line then
        for _, choice in ipairs(line.choices) do
            choices[#choices + 1] = {id = choice.id, label = choice.label}
        end
    end
    return {}, { values = {
        ["game/quest_title"] = quest.title,
        ["game/objective"] = quest.objective,
        ["game/briefing"] = if line then line.speaker .. ": " .. line.text else "",
        ["game/follow_up"] = if next_line then next_line.text else "",
        ["game/gear"] = if gear then {{id = gear.id, label = gear.name}} else {},
        ["game/current_dialogue"] = line_id or "",
        ["game/dialogue_reply"] = "",
        ["game/dialogue_choices"] = choices,
    } }
end
