-- The bible step: read one chapter for names, state, hints, glossary and progress.
local function prompt(ctx)
  local bible = ctx.input.Bible or {}
  local lines = { "Known entities:" }
  for _, entity in ipairs(bible.entities or {}) do
    local names = {}
    for _, name in ipairs(entity.names or {}) do
      local mark = ""
      if name.primary then
        mark = ", primary"
      end
      names[#names + 1] = name.text .. " (" .. name.kind .. mark .. ")"
    end
    lines[#lines + 1] = "- " .. entity.id .. " [" .. entity.kind .. "] names: " .. table.concat(names, ", ")
    if entity.state and #entity.state > 0 then
      local facts = {}
      for _, fact in ipairs(entity.state) do
        facts[#facts + 1] = fact.field .. "=" .. fact.value
      end
      lines[#lines + 1] = "  state: " .. table.concat(facts, "; ")
    end
    if entity.hints and #entity.hints > 0 then
      local hints = {}
      for _, hint in ipairs(entity.hints) do
        local text = hint.field .. "=" .. table.concat(hint.values or {}, ", ")
        if hint.avoid and #hint.avoid > 0 then
          text = text .. " avoid " .. table.concat(hint.avoid, ", ")
        end
        if hint.confirmed then
          text = text .. " confirmed"
        end
        hints[#hints + 1] = text
      end
      lines[#lines + 1] = "  hints: " .. table.concat(hints, "; ")
    end
  end
  if #(bible.glossary or {}) > 0 then
    lines[#lines + 1] = "Glossary:"
    for _, entry in ipairs(bible.glossary) do
      lines[#lines + 1] = "- " .. entry.term .. " => " .. entry.say_as .. ": " .. entry.note
    end
  end
  if #(bible.progress or {}) > 0 then
    lines[#lines + 1] = "Recent progress:"
    for _, entry in ipairs(bible.progress) do
      local detail = "- " .. entry.chapter .. ": " .. entry.summary
      local extras = {}
      if entry.place and entry.place ~= "" then
        extras[#extras + 1] = "place=" .. entry.place
      end
      if entry.present and #entry.present > 0 then
        extras[#extras + 1] = "present=" .. table.concat(entry.present, ", ")
      end
      if #extras > 0 then
        detail = detail .. " (" .. table.concat(extras, "; ") .. ")"
      end
      lines[#lines + 1] = detail
    end
  end
  local excerpt = ctx.input.previous_excerpt or ""
  if excerpt ~= "" then
    lines[#lines + 1] = "Previous chapter ending:\n" .. excerpt
  end
  local holes = ctx.input.missing or {}
  if #holes > 0 then
    lines[#lines + 1] = "Not processed: " .. table.concat(holes, ", ")
  end
  return {
    {
      name = "how",
      order = 10,
      text = ([[
Read this chapter for names, state, hints, glossary and progress.
Answer with one JSON value: {"entities": [{"ref": "E-1 or new:<key>", "kind": "character|place|thing", "names": [{"text": "...", "kind": "real|alias|title|description"}], "state": [{"field": "...", "value": "..."}], "hints": [{"field": "...", "values": ["..."], "avoid": ["..."]}]}], "glossary": [{"term": "...", "say_as": "...", "note": "..."}], "progress": {"summary": "...", "present": ["<ref>"], "place": null}} and nothing else.
Use an existing entity's ref (E-n), or new:<key> for one this chapter adds, in entities and in progress. Set progress.place to that ref when an entity is the place; use JSON null, not the string "null", when no entity is the place.
For every character, include a hint with field "voice", values from ["female", "male", "young", "adult", "old"] when evident from the text, and avoid the opposite gender (for example, {"field": "voice", "values": ["female", "young"], "avoid": ["male"]}).
Glossary lists known terms; add a glossary entry only for a new term, not one already listed.
]]):gsub("%s+$", ""),
    },
    {
      name = "memory",
      order = 20,
      text = table.concat(lines, "\n"),
    },
  }
end

return {
  point = "digest.bible",
  needs = { bible = { "names", "state", "hints", "glossary", "progress" } },
  prompt = prompt,
  post = function(ctx, raw)
    local entities = {}
    for _, entity in ipairs(raw.entities or {}) do
      entities[#entities + 1] = {
        ref = entity.ref,
        kind = entity.kind,
        names = entity.names or {},
        state = entity.state or {},
        hints = entity.hints or {},
      }
    end
    local glossary = {}
    for _, entry in ipairs(raw.glossary or {}) do
      glossary[#glossary + 1] = {
        term = entry.term,
        say_as = entry.say_as,
        note = entry.note,
      }
    end
    local progress = nil
    if raw.progress ~= nil then
      local place = raw.progress.place
      if place == "null" or place == "" then
        place = nil
      end
      progress = {
        summary = raw.progress.summary,
        present = raw.progress.present or {},
        place = place,
      }
    end
    return { entities = entities, glossary = glossary, progress = progress }
  end,
  gate = function(ctx, output)
    local progress = output.progress
    if type(progress) ~= "table" or type(progress.summary) ~= "string" or progress.summary:match("^%s*$") then
      return {
        action = "retry",
        code = "no_progress",
        feedback = "Say what happened in this chapter.",
        why = "the progress has no summary",
      }
    end
    return { action = "next" }
  end,
}
