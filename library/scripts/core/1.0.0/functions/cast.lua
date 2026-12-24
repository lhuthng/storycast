-- The render.cast step: picks a voice for each entity, role and anonymous
-- profile from the engine's voice registry.

local function contains(list, item)
  for _, value in ipairs(list) do
    if value == item then
      return true
    end
  end
  return false
end

local function append_unique(list, item)
  if not contains(list, item) then
    list[#list + 1] = item
  end
end

local function string_list(value)
  local out = {}
  if type(value) ~= "table" then
    return out
  end
  for _, item in ipairs(value) do
    if type(item) == "string" then
      out[#out + 1] = item
    end
  end
  return out
end

local function wish(value)
  if type(value) ~= "table" then
    value = {}
  end
  return { tags = string_list(value.tags), avoid = string_list(value.avoid) }
end

local function wishes(input)
  local out = {}
  if type(input.wishes) == "table" then
    for key, value in pairs(input.wishes) do
      out[key] = wish(value)
    end
  end
  return out
end

local function hint_wish(bible, entity)
  local tags = {}
  local avoid = {}
  for _, item in ipairs((bible and bible.entities) or {}) do
    if item.id == entity then
      for _, hint in ipairs(item.hints or {}) do
        if hint.field == "voice" or hint.field == "gender" or hint.field == "age" then
          for _, tag in ipairs(hint.values or {}) do
            append_unique(tags, tag)
          end
          for _, tag in ipairs(hint.avoid or {}) do
            append_unique(avoid, tag)
          end
        end
      end
    end
  end
  return { tags = tags, avoid = avoid }
end

local function slots_for(casting, profile)
  local anon = type(casting) == "table" and type(casting.anonymous) == "table"
    and casting.anonymous or {}
  local value = anon.voices_per_profile
  if type(value) == "table" then
    value = value[profile]
  end
  local number = nil
  if type(value) == "number" and value >= 0 and value == math.floor(value) then
    number = value
  end
  return math.max(number or 2, 1)
end

local function mode(casting)
  local anon = type(casting) == "table" and type(casting.anonymous) == "table"
    and casting.anonymous or {}
  if type(anon.mode) == "string" then
    return anon.mode
  end
  return "combo"
end

local function base_tag(tag)
  return tag:match("^[^-]*") or tag
end

local function speaks(voice, target)
  if target == "" then
    return true
  end
  for _, language in ipairs(voice.languages or {}) do
    if language == target or base_tag(language) == base_tag(target) then
      return true
    end
  end
  return false
end

local function eligible(engine, target)
  local out = {}
  for _, voice in ipairs(engine.voices) do
    if speaks(voice, target) then
      out[#out + 1] = voice
    end
  end
  return out
end

local function seed(base, text)
  local input = tostring(base or 0) .. ":" .. text
  local h = 0xcbf29ce484222325
  for i = 1, #input do
    local b = string.byte(input, i)
    h = (h ~ b) * 0x00000100000001b3
  end
  return h
end

local function unsigned_mod(h, n)
  local hi = (h >> 32) & 0xffffffff
  local lo = h & 0xffffffff
  return (hi * (4294967296 % n) + lo) % n
end

local function pick(engine, target, tags, avoid, value)
  local base = eligible(engine, target)
  if #base == 0 then
    return nil
  end
  local found = {}
  if #tags == 0 then
    found = base
  else
    local best = 0
    for _, voice in ipairs(base) do
      local drop = false
      for _, tag in ipairs(voice.tags or {}) do
        if contains(avoid, tag) then
          drop = true
          break
        end
      end
      if not drop then
        local shared = 0
        for _, tag in ipairs(voice.tags or {}) do
          if contains(tags, tag) then
            shared = shared + 1
          end
        end
        if shared > 0 then
          if shared > best then
            best = shared
            found = {}
          end
          if shared == best then
            found[#found + 1] = voice
          end
        end
      end
    end
  end
  if #found == 0 then
    found = base
  end
  return found[unsigned_mod(value, #found) + 1]
end

local function profile_tags(profile)
  local out = {}
  local text = profile .. "+"
  for part in string.gmatch(text, "([^+]*)%+") do
    if part:match("%S") then
      out[#out + 1] = part
    end
  end
  return out
end

local function fits(engine, target, profile, avoid)
  local required = profile_tags(profile)
  local out = {}
  for _, voice in ipairs(eligible(engine, target)) do
    local ok = true
    for _, tag in ipairs(required) do
      if not contains(voice.tags or {}, tag) then
        ok = false
        break
      end
    end
    if ok then
      for _, tag in ipairs(voice.tags or {}) do
        if contains(avoid, tag) then
          ok = false
          break
        end
      end
    end
    if ok then
      out[#out + 1] = voice
    end
  end
  return out
end

local function has_narrator(script)
  for _, line in ipairs(script.lines or {}) do
    local speaker = line.speaker or {}
    if speaker.kind == "narrator" then
      return true
    end
  end
  return false
end

local function copy_entry(entry)
  return {
    entity = entry.entity,
    voice = entry.voice,
    pinned = entry.pinned == true,
  }
end

local function copy_slot(slot)
  return { profile = slot.profile, n = slot.n, voice = slot.voice }
end

local function has_entity(entries, id)
  for _, entry in ipairs(entries) do
    if entry.entity == id then
      return true
    end
  end
  return false
end

local function has_slot(slots, profile, n)
  for _, slot in ipairs(slots) do
    if slot.profile == profile and (n == nil or slot.n == n) then
      return true
    end
  end
  return false
end

local function same_entries(left, right)
  if #left ~= #right then
    return false
  end
  for i = 1, #right do
    local a, b = left[i], right[i]
    if a.entity ~= b.entity or a.voice ~= b.voice or a.pinned ~= b.pinned then
      return false
    end
  end
  return true
end

local function same_slots(left, right)
  if #left ~= #right then
    return false
  end
  for i = 1, #right do
    local a, b = left[i], right[i]
    if a.profile ~= b.profile or a.n ~= b.n or a.voice ~= b.voice then
      return false
    end
  end
  return true
end

local function ensure_role(slots, role, tag, wished, engine, target, base)
  if has_slot(slots, role, 1) then
    return
  end
  local wanted = wished[role]
  local tags = wanted and wanted.tags or { tag }
  local avoid = wanted and wanted.avoid or {}
  local voice = pick(engine, target, tags, avoid, seed(base, "role:" .. role))
  if not voice then
    error(string.format("no voice speaks %q for %s", target, role))
  end
  slots[#slots + 1] = { profile = role, n = 1, voice = voice.id }
end

return {
  point = "render.cast",
  summary = "Choose a voice for each speaker in the cast.",
  tags = { "render", "cast" },
  program = function(ctx, input, extra)
    local bible = input.Bible
    if bible == nil then
      error("render.cast has no Bible")
    end
    local scripts = {}
    for _, entry in ipairs(input.Scripts or {}) do
      if type(entry) ~= "table" or entry.script == nil then
        error("a script entry has no script")
      end
      scripts[#scripts + 1] = entry.script
    end
    local engine = extra.engine
    local engine_name = engine.name
    local target = extra.target or ""
    local profiles = extra.profiles or {}
    local casting = extra.casting or {}
    local announce_title = extra.announce_title ~= false
    local old = extra.old or { version = 0, engine = "", entries = {}, slots = {} }
    local wished = wishes(input)
    local by_id = {}
    for _, voice in ipairs(engine.voices or {}) do
      by_id[voice.id] = voice
    end

    local known = {}
    for _, ent in ipairs((input.Bible or {}).entities or {}) do
      if type(ent) == "table" and ent.id then
        known[ent.id] = true
      end
    end

    local same_engine = old.engine == engine_name
    local entries = {}
    for _, entry in ipairs(old.entries or {}) do
      if known[entry.entity] then
        if same_engine then
          entries[#entries + 1] = copy_entry(entry)
        elseif entry.pinned then
          local voice = by_id[entry.voice]
          if voice and speaks(voice, target) then
            entries[#entries + 1] = copy_entry(entry)
          end
        end
      end
    end
    local slots = {}
    for _, slot in ipairs(old.slots or {}) do
      if same_engine or by_id[slot.voice] then
        slots[#slots + 1] = copy_slot(slot)
      end
    end

    local speakers = {}
    local narrator = announce_title and #scripts > 0
    local seen_profiles = {}
    for _, script in ipairs(scripts) do
      if has_narrator(script) then
        narrator = true
      end
      for _, line in ipairs(script.lines or {}) do
        local speaker = line.speaker or {}
        if speaker.kind == "entity" and not contains(speakers, speaker.id) then
          speakers[#speakers + 1] = speaker.id
        end
      end
      for _, anonymous in ipairs(script.anonymous or {}) do
        append_unique(seen_profiles, anonymous.profile)
      end
    end
    for _, profile in ipairs(seen_profiles) do
      if not contains(profiles, profile) then
        error(string.format("anonymous profile %q is not declared by the adapter", profile))
      end
    end

    local function no_voice(who)
      if #eligible(engine, target) == 0 then
        return string.format("no voice speaks %q for %s", target, who)
      end
      return "no voice in the registry fits " .. who
    end

    local cast_salt = (ctx.rand and ctx.rand(0x7fffffff)) or 0
    for _, id in ipairs(speakers) do
      if not has_entity(entries, id) then
        local wanted = wished[id] or hint_wish(bible, id)
        local voice = pick(engine, target, wanted.tags, wanted.avoid, seed(cast_salt, "entity:" .. id))
        if not voice then
          error(no_voice(id))
        end
        entries[#entries + 1] = { entity = id, voice = voice.id, pinned = false }
      end
    end
    if narrator then
      ensure_role(slots, "Narrator", "narrator", wished, engine, target, cast_salt)
    end

    local how = mode(casting)
    if how == "narrator" then
      if #seen_profiles > 0 and not has_slot(slots, "anonymous") then
        local narrator_voice = nil
        for _, slot in ipairs(slots) do
          if slot.profile == "Narrator" then
            narrator_voice = slot.voice
            break
          end
        end
        local tags = {}
        if narrator_voice and by_id[narrator_voice] then
          tags = by_id[narrator_voice].tags or {}
        end
        local voices = eligible(engine, target)
        local found = {}
        for _, voice in ipairs(voices) do
          if #tags == 0 then
            found[#found + 1] = voice
          else
            for _, tag in ipairs(voice.tags or {}) do
              if contains(tags, tag) then
                found[#found + 1] = voice
                break
              end
            end
          end
        end
        if narrator_voice then
          local filtered = {}
          for _, voice in ipairs(found) do
            if voice.id ~= narrator_voice then
              filtered[#filtered + 1] = voice
            end
          end
          found = filtered
        end
        if #found == 0 then
          for _, voice in ipairs(voices) do
            if not narrator_voice or voice.id ~= narrator_voice then
              found[#found + 1] = voice
            end
          end
        end
        if #found == 0 then
          found = voices
        end
        if #found == 0 then
          error(no_voice("anonymous"))
        end
        local choice = found[unsigned_mod(seed(cast_salt, "anonymous:narrator"), #found) + 1]
        slots[#slots + 1] = { profile = "anonymous", n = 1, voice = choice.id }
      end
    else
      for _, profile in ipairs(seen_profiles) do
        local avoid = wished[profile] and wished[profile].avoid or {}
        local fitting = fits(engine, target, profile, avoid)
        if #fitting == 0 then
          -- No voice fits the profile: fall back to the Narrator voice.
          local fallback = nil
          for _, slot in ipairs(slots) do
            if slot.profile == "Narrator" then
              fallback = slot.voice
              break
            end
          end
          if not fallback then
            local voice = pick(engine, target, { "narrator" }, {}, seed(cast_salt, "role:Narrator"))
            if not voice then
              error(no_voice(profile))
            end
            fallback = voice.id
          end
          local kept = {}
          for _, slot in ipairs(slots) do
            if slot.profile ~= profile then
              kept[#kept + 1] = slot
            end
          end
          kept[#kept + 1] = { profile = profile, n = 1, voice = fallback }
          slots = kept
        else
          -- `voices_per_profile` is a ceiling, not a minimum.
          local count = math.min(slots_for(casting, profile), #fitting)
          local kept = {}
          for _, slot in ipairs(slots) do
            if slot.profile ~= profile or slot.n <= count then
              kept[#kept + 1] = slot
            end
          end
          slots = kept
          local existing = {}
          for _, slot in ipairs(slots) do
            if slot.profile == profile then
              existing[slot.n] = true
            end
          end
          for n = 1, count do
            if not existing[n] then
              local used = {}
              for _, slot in ipairs(slots) do
                if slot.profile == profile then
                  used[slot.voice] = true
                end
              end
              local free = {}
              for _, voice in ipairs(fitting) do
                if not used[voice.id] then
                  free[#free + 1] = voice
                end
              end
              if #free > 0 then
                local choice = free[unsigned_mod(seed(cast_salt, "slot:" .. profile .. ":" .. tostring(n)), #free) + 1]
                slots[#slots + 1] = { profile = profile, n = n, voice = choice.id }
              end
            end
          end
        end
      end
    end

    local changed = old.engine ~= engine_name
      or not same_entries(old.entries or {}, entries)
      or not same_slots(old.slots or {}, slots)
    return {
      version = changed and ((old.version or 0) + 1) or (old.version or 0),
      engine = engine_name,
      entries = entries,
      slots = slots,
    }
  end,
}
