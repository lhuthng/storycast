-- The render.lines step: one TakeSpec for each line and the title when it is
-- announced, with voices from the cast.

local QUOTE_PAIRS = {
  { '"', '"' },
  { '“', '”' },
  { '‘', '’' },
  { "'", "'" },
  { '「', '」' },
  { '『', '』' },
}

local function strip_outer_quotes(text)
  local out = text
  while true do
    local trimmed = out:gsub("^%s+", ""):gsub("%s+$", "")
    local inner = nil
    for _, pair in ipairs(QUOTE_PAIRS) do
      local open, close = pair[1], pair[2]
      if #trimmed > #open + #close
        and trimmed:sub(1, #open) == open
        and trimmed:sub(-#close) == close
      then
        local body = trimmed:sub(#open + 1, -#close - 1)
        if body:match("%S") then
          inner = body
          break
        end
      end
    end
    if inner == nil then
      return trimmed
    end
    out = inner
  end
end

local function take_text(text)
  if type(text) ~= "string" then
    return ""
  end
  local s = strip_outer_quotes(text)
  return (s:gsub("^%s*[%.%?!,:;]+%s*", ""))
end

local function is_speakable(text)
  if type(text) ~= "string" then
    return false
  end
  for _, cp in utf8.codes(text) do
    if (cp >= 48 and cp <= 57) or (cp >= 65 and cp <= 90) or (cp >= 97 and cp <= 122) then
      return true
    end
    if cp >= 0xC0
      and not (cp >= 0x2000 and cp <= 0x206F)
      and not (cp >= 0x2190 and cp <= 0x27BF)
      and not (cp >= 0x3000 and cp <= 0x303F)
      and not (cp >= 0xFE00 and cp <= 0xFE0F)
      and not (cp >= 0xFF01 and cp <= 0xFF0F)
      and not (cp >= 0xFF1A and cp <= 0xFF20)
      and not (cp >= 0xFF3B and cp <= 0xFF40)
      and not (cp >= 0xFF5B and cp <= 0xFF65)
      and not (cp >= 0x1F000 and cp <= 0x1FAFF)
    then
      return true
    end
  end
  return false
end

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

local function line_marks(script, line_id, text)
  local marks = {}
  local chars = utf8.len(text) or #text
  for i, cue in ipairs(script.cues or {}) do
    local anchor = cue.anchor or {}
    if anchor.at == "line"
      and anchor.line == line_id
      and type(anchor.pos) == "number"
    then
      local offset = anchor.pos
      if offset > 0 and offset < chars then
        marks[#marks + 1] = { cue = i, offset = offset }
      end
    end
  end
  table.sort(marks, function(a, b)
    if a.offset ~= b.offset then
      return a.offset < b.offset
    end
    return a.cue < b.cue
  end)
  return marks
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
        text = take_text(input.title),
        tokens = {},
        controls = { moods = {} },
        salt = 0,
        marks = {},
      }
    end
    for _, line in ipairs(script.lines or {}) do
      local text = take_text(line.text)
      if is_speakable(text) then
        local speaker = line.speaker or {}
        local voice = voice_for(chapter, script, cast, speaker, ranks, mode)
        takes[#takes + 1] = {
          id = line.id,
          speaker = speaker,
          voice = voice,
          text = text,
          tokens = line.tokens or {},
          controls = { moods = line.mood or {} },
          salt = salt_of(settings, line.id),
          marks = line_marks(script, line.id, text),
        }
      end
    end
    return takes
  end,
}
