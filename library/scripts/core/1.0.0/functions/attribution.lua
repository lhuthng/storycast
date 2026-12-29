-- The attribution step: give every event of a part a speaker.
local function lower(text)
  return string.lower(text or "")
end

local function whole_word(text, needle)
  if needle == "" then
    return false
  end
  local at = 1
  while true do
    local found = string.find(text, needle, at, true)
    if not found then
      return false
    end
    local before = found > 1 and string.sub(text, found - 1, found - 1) or ""
    local after = string.sub(text, found + #needle, found + #needle)
    if not before:match("[%w_]") and not after:match("[%w_]") then
      return true
    end
    at = found + 1
  end
end

local function names_match(name, candidate)
  local left = lower(name)
  local right = lower(candidate)
  return left == right or whole_word(left, right) or whole_word(right, left)
end

local function find_entity(entities, name)
  for _, entity in ipairs(entities or {}) do
    for _, named in ipairs(entity.names or {}) do
      if names_match(named.text, name) then
        return entity
      end
    end
  end
  return nil
end

local function profiles(ctx)
  local allowed = (ctx.vocab and ctx.vocab.anonymous) or {}
  local names = {}
  for _, profile in ipairs(allowed) do
    names[#names + 1] = profile
  end
  return names
end

local function is_allowed(allowed, profile)
  for _, name in ipairs(allowed) do
    if name == profile then
      return true
    end
  end
  return false
end

local function prompt(ctx)
  local bible = (ctx.input and ctx.input.Bible) or {}
  local entities = bible.entities or {}
  local lines = {}
  if #entities == 0 then
    lines[#lines + 1] = "No known entity is named in this part."
  else
    for _, entity in ipairs(entities) do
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
  end
  local allowed = profiles(ctx)
  local profile_text
  if #allowed == 0 then
    profile_text = "No anonymous profile is allowed."
  else
    profile_text = "Anonymous profiles: " .. table.concat(allowed, ", ") .. "."
  end
  return {
    {
      name = "how",
      order = 10,
      text = [[
Attribute every event in this part to a speaker. Name every event once in "speakers", including narration and thoughts, and list thought event ids in "thoughts" too.
An event whose prepared kind is narration can still be an inner thought: when the text is direct inner speech, list its id in "thoughts" and give it the thinker's speaker (never Narrator). Otherwise a narration event is Narrator.
Answer with one JSON value: {"anonymous": [{"key": "a", "profile": "woman+young"}], "speakers": [{"event": "<event id>", "as": "E-3"}], "thoughts": ["<event id>"]} and nothing else.
"as" is "Narrator", an entity id from the listed entities, "anon:<key>" for an entry in anonymous, or "new:<name>" when the text names a speaker the bible lacks.
Every event needs one legal speaker: narration uses Narrator unless it is listed in thoughts; dialogue and thoughts use an entity id, "anon:<key>", or "new:<name>", never Narrator. A figure called by a fixed label is an entity, never anonymous.
A special character named by the prompt is its entity id, never "new:<name>".
]],
    },
    {
      name = "entities",
      order = 20,
      text = table.concat(lines, "\n"),
    },
    {
      name = "profiles",
      order = 30,
      text = profile_text,
    },
  }
end

local function resolve_profile(allowed, candidate)
  if type(candidate) ~= "string" then
    return nil
  end
  if is_allowed(allowed, candidate) then
    return candidate
  end
  local norm = candidate:match("^%s*(.-)%s*$"):lower():gsub("[%s%-]+", "_")
  for _, item in ipairs(allowed) do
    if item:lower():gsub("[%s%-]+", "_") == norm then
      return item
    end
  end
  return nil
end

local function post(ctx, raw)
  local input = ctx.input or {}
  local part = input.PreparedPart or {}
  local event_kinds = {}
  for _, ev in ipairs(part.events or {}) do
    event_kinds[ev.id] = ev.kind
  end
  local snapshot = ((ctx.book or {}).Bible or {})
  local entities = snapshot.entities or {}
  local by_id = {}
  for _, entity in ipairs(entities) do
    by_id[entity.id] = entity
  end
  local allowed = profiles(ctx)
  local anon_by_key = {}
  for _, entry in ipairs(raw.anonymous or {}) do
    anon_by_key[tostring(entry.key)] = entry.profile or ""
  end
  local numbered = {}
  local anonymous = {}
  local speakers = {}
  local seen_event = {}
  local roster = {}
  local seen_roster = {}
  local unresolved = {}
  local bad_profiles = {}
  local bad_seen = {}
  for _, call in ipairs(raw.speakers or {}) do
    local event = call.event
    if event_kinds[event] ~= nil and not seen_event[event] then
      seen_event[event] = true
      local as = call.as
      local speaker = nil
      local name = nil
      if as == "Narrator" then
        speaker = { kind = "narrator" }
      elseif type(as) == "string" and as:match("^E%-") then
        if by_id[as] then
          speaker = { kind = "entity", id = as }
        else
          name = as
        end
      elseif type(as) == "string" and as:match("^new:") then
        local wanted = as:sub(5)
        local entity = find_entity(entities, wanted)
        if entity then
          speaker = { kind = "entity", id = entity.id }
        else
          name = wanted
        end
      elseif type(as) == "string" and as:match("^anon:") then
        local key = as:sub(6)
        local raw_profile = anon_by_key[key]
        local profile = resolve_profile(allowed, raw_profile)
        if profile == nil then
          profile = resolve_profile(allowed, key)
        end
        if profile ~= nil then
          local n = numbered[key]
          if not n then
            n = #anonymous + 1
            numbered[key] = n
            anonymous[#anonymous + 1] = { n = n, profile = profile }
          end
          speaker = { kind = "unnumbered", n = n }
        elseif raw_profile ~= nil then
          if not bad_seen[key] then
            bad_seen[key] = true
            bad_profiles[#bad_profiles + 1] = { key = key, profile = raw_profile }
          end
        else
          if not bad_seen["missing:" .. key] then
            bad_seen["missing:" .. key] = true
            bad_profiles[#bad_profiles + 1] = { key = key, profile = "" }
          end
        end
      else
        name = tostring(as)
      end
      if name ~= nil then
        unresolved[#unresolved + 1] = { event = event, name = name }
      end
      if speaker ~= nil then
        speakers[#speakers + 1] = { event = event, speaker = speaker }
        if speaker.kind == "entity" and not seen_roster[speaker.id] then
          seen_roster[speaker.id] = true
          roster[#roster + 1] = speaker.id
        end
      end
    end
  end
  local thoughts = {}
  local seen_thought = {}
  for _, id in ipairs(raw.thoughts or {}) do
    if event_kinds[id] ~= nil and not seen_thought[id] then
      seen_thought[id] = true
      thoughts[#thoughts + 1] = id
    end
  end
  -- If narration is attributed to a character, auto-mark it as an internal thought.
  for _, call in ipairs(speakers) do
    if event_kinds[call.event] == "narration"
      and call.speaker.kind ~= "narrator"
      and not seen_thought[call.event]
    then
      seen_thought[call.event] = true
      thoughts[#thoughts + 1] = call.event
    end
  end
  return {
    part = part.id,
    speakers = speakers,
    roster = roster,
    anonymous = anonymous,
    thoughts = thoughts,
    unresolved = unresolved,
    bad_profiles = bad_profiles,
  }
end

local function gate(ctx, output)
  local part = (ctx.input or {}).PreparedPart or {}
  local events = part.events or {}
  local unresolved = output.unresolved or {}
  if #unresolved > 0 then
    local entry = unresolved[1]
    local text = ""
    for _, event in ipairs(events) do
      if event.id == entry.event then
        text = event.text or ""
      end
    end
    if ((ctx.step and ctx.step.attempt) or 1) <= 1 then
      return {
        action = "retry",
        code = "unknown_speaker",
        feedback = "Speaker \"" .. tostring(entry.name) .. "\" on event " .. tostring(entry.event)
          .. " is not in the bible. If this is an unnamed or generic role, use \"anon:<key>\" with an allowed profile instead; if it is a known character, use their listed E-n id; only repeat \"new:<name>\" if it is a genuine proper name missing from the bible.",
        why = "a speaker is not in the bible",
      }
    end
    return {
      action = "back",
      code = "unknown_speaker",
      feedback = "Part " .. tostring(part.id) .. ", event " .. tostring(entry.event)
        .. " (\"" .. text .. "\"): speaker \"" .. tostring(entry.name)
        .. "\" is not in the bible.",
      why = "a speaker is not in the bible",
    }
  end
  local bad = output.bad_profiles or {}
  if #bad > 0 then
    local allowed = profiles(ctx)
    local feedback
    if #allowed == 0 then
      feedback = "This adapter allows no anonymous speaker; use an entity or Narrator."
    else
      feedback = "Use only these anonymous profiles: " .. table.concat(allowed, ", ") .. "."
    end
    return {
      action = "retry",
      code = "unknown_profile",
      feedback = feedback,
      why = "an anonymous profile is not in the adapter's list",
    }
  end
  local known = {}
  for _, event in ipairs(events) do
    known[event.id] = true
  end
  local counts = {}
  local unknown = {}
  for _, call in ipairs(output.speakers or {}) do
    if known[call.event] then
      counts[call.event] = (counts[call.event] or 0) + 1
    else
      unknown[#unknown + 1] = tostring(call.event)
    end
  end
  local missing = {}
  local repeated = {}
  for _, event in ipairs(events) do
    local count = counts[event.id] or 0
    if count == 0 then
      missing[#missing + 1] = tostring(event.id)
    elseif count > 1 then
      repeated[#repeated + 1] = tostring(event.id)
    end
  end
  if #missing > 0 or #repeated > 0 or #unknown > 0 then
    local parts = {}
    if #missing > 0 then
      parts[#parts + 1] = "missing: " .. table.concat(missing, ", ")
    end
    if #repeated > 0 then
      parts[#parts + 1] = "repeated: " .. table.concat(repeated, ", ")
    end
    if #unknown > 0 then
      parts[#parts + 1] = "not in this part: " .. table.concat(unknown, ", ")
    end
    return {
      action = "retry",
      code = "cover",
      feedback = "Name every event once; " .. table.concat(parts, "; ") .. ".",
      why = "the speakers do not name every event once",
    }
  end
  local kinds = {}
  local texts = {}
  for _, event in ipairs(events) do
    kinds[event.id] = event.kind
    texts[event.id] = event.text or ""
  end
  local thought_ids = {}
  for _, id in ipairs(output.thoughts or {}) do
    thought_ids[id] = true
  end
  for _, call in ipairs(output.speakers or {}) do
    local kind = kinds[call.event]
    local is_thought = kind == "thought" or thought_ids[call.event] == true
    local speaker = call.speaker or {}
    if ((kind == "narration" and not is_thought) and speaker.kind ~= "narrator")
      or ((kind == "dialogue" or is_thought) and speaker.kind == "narrator") then
      local who = tostring(speaker.kind)
      if speaker.kind == "entity" then
        who = tostring(speaker.id)
      elseif speaker.kind == "unnumbered" then
        who = "anonymous " .. tostring(speaker.n)
      elseif speaker.kind == "anonymous" then
        who = "anonymous"
      end
      return {
        action = "retry",
        code = "speaker_rule",
        feedback = "Part " .. tostring(part.id) .. ", event " .. tostring(call.event)
          .. " (" .. tostring(kind) .. " as " .. who .. ", \""
          .. tostring(texts[call.event] or "") .. "\"): narration must be Narrator unless it is listed in thoughts; "
          .. "dialogue and thought must not be Narrator. Legal answer: Narrator for "
          .. "narration; an entity id, anon:<key>, or new:<name> for dialogue or thought.",
        why = "a speaker breaks the narration rule",
      }
    end
  end
  for _, id in ipairs(output.thoughts or {}) do
    if not known[id] then
      return {
        action = "retry",
        code = "thoughts",
        feedback = "Thoughts are event ids of this part.",
        why = "a thought is not an event of this part",
      }
    end
  end
  return { action = "next" }
end

return {
  point = "digest.attribution",
  summary = "Assign a speaker (entity, narrator, or anonymous) to every event in a part.",
  prompt = prompt,
  post = post,
  gate = gate,
}
