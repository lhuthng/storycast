-- The render.lines step: one TakeSpec for each line and the title when it is
-- announced, with voices from the cast.

local function slot_voice(cast, profile, n)
  for _, slot in ipairs(cast.slots or {}) do
    if slot.profile == profile and slot.n == n then
      return slot.voice
    end
  end
  return nil
end

local function role_voice(cast, role)
  return slot_voice(cast, role, 1)
end

local function profile_for(script, n)
  for _, entry in ipairs(script.anonymous or {}) do
    if entry.n == n then
      return entry.profile
    end
  end
  return nil
end

local function salt_of(settings, line_id)
  local takes = type(settings) == "table" and settings.takes or nil
  local salts = type(takes) == "table" and takes.salts or nil
  local value = type(salts) == "table" and salts[line_id] or nil
  if type(value) == "number" and value >= 0 and value == math.floor(value) then
    if value > 0xffffffff then
      return 0xffffffff
    end
    return value
  end
  return 0
end

local function voice_for(chapter, script, cast, speaker, ranks, mode)
  local kind = speaker.kind
  if kind == "entity" then
    for _, entry in ipairs(cast.entries or {}) do
      if entry.entity == speaker.id then
        return entry.voice
      end
    end
    error("no voice in the cast for speaker " .. tostring(speaker.id))
  elseif kind == "narrator" then
    local voice = role_voice(cast, "Narrator")
    if not voice then
      error("no voice in the cast for speaker Narrator")
    end
    return voice
  elseif kind == "system" then
    local voice = role_voice(cast, "System")
    if not voice then
      error("no voice in the cast for speaker System")
    end
    return voice
  elseif kind == "unnumbered" then
    error("speaker anonymous " .. tostring(speaker.n) .. " is not numbered")
  elseif kind == "anonymous" then
    if speaker.chapter ~= chapter then
      error(
        "anonymous speaker "
          .. tostring(speaker.chapter)
          .. ":"
          .. tostring(speaker.n)
          .. " is not in chapter "
          .. chapter
      )
    end
    local profile = profile_for(script, speaker.n)
    if not profile then
      error("no profile for anonymous speaker " .. chapter .. ":" .. tostring(speaker.n))
    end
    if mode == "narrator" then
      local voice = slot_voice(cast, "anonymous", 1)
      if not voice then
        error("no narrator voice for anonymous speakers")
      end
      return voice
    end
    local count = 0
    for _, slot in ipairs(cast.slots or {}) do
      if slot.profile == profile and slot.n > count then
        count = slot.n
      end
    end
    if count == 0 then
      error(string.format("the cast has no slots for anonymous profile %q", profile))
    end
    local rank = (ranks[profile] and ranks[profile][speaker.n]) or 0
    local slot_n = (rank % count) + 1
    local voice = slot_voice(cast, profile, slot_n)
    if not voice then
      error(string.format(
        "the cast has no slot %d for anonymous profile %q",
        slot_n, profile
      ))
    end
    return voice
  end
  error("unknown speaker kind " .. tostring(kind))
end

return {
  point = "render.lines",
  summary = "Build one speech take spec for each line and the title.",
  tags = { "render", "text" },
  program = function(ctx, input)
    local chapter = ctx.step.id
    if chapter == nil then
      error("render.lines runs on a chapter")
    end
    local script = input.Script
    if script == nil then
      error("render.lines has no Script")
    end
    if script.chapter ~= chapter then
      error("Script names chapter " .. tostring(script.chapter) .. ", not " .. chapter)
    end
    local cast = input.Cast
    if cast == nil then
      error("render.lines has no Cast")
    end
    local settings = ctx.settings or {}
    local casting = type(settings.casting) == "table" and settings.casting or {}
    local anonymous = type(casting.anonymous) == "table" and casting.anonymous or {}
    local mode = type(anonymous.mode) == "string" and anonymous.mode or "combo"

    local ranks = {}
    local next_rank = {}
    for _, line in ipairs(script.lines or {}) do
      local speaker = line.speaker or {}
      if speaker.kind == "anonymous" and speaker.chapter == chapter then
        local profile = profile_for(script, speaker.n)
        if profile then
          ranks[profile] = ranks[profile] or {}
          if ranks[profile][speaker.n] == nil then
            local at = next_rank[profile] or 0
            ranks[profile][speaker.n] = at
            next_rank[profile] = at + 1
          end
        end
      end
    end

    local takes = {}
    local book = type(settings.book) == "table" and settings.book or {}
    if book.announce_title ~= false then
      local voice = role_voice(cast, "Narrator")
      if not voice then
        error("no voice in the cast for speaker Narrator")
      end
      takes[#takes + 1] = {
        id = chapter .. "#title",
        speaker = { kind = "narrator" },
        voice = voice,
        text = input.title or "",
        tokens = {},
        controls = { moods = {} },
        salt = 0,
      }
    end
    for _, line in ipairs(script.lines or {}) do
      local speaker = line.speaker or {}
      local voice = voice_for(chapter, script, cast, speaker, ranks, mode)
      takes[#takes + 1] = {
        id = line.id,
        speaker = speaker,
        voice = voice,
        text = line.text or "",
        tokens = line.tokens or {},
        controls = { moods = line.mood or {} },
        salt = salt_of(settings, line.id),
      }
    end
    return takes
  end,
}
