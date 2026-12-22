-- The render.sound step: picks one sound file for each cue from the pool.

local PRIME = 0x00000100000001b3
local OFFSET = 0xcbf29ce484222325
local TWO32 = 4294967296
local ROLL_PRIME = -7046029254386353131

local function eat(h, s)
  for i = 1, #s do
    h = h ~ string.byte(s, i)
    h = h * PRIME
  end
  h = h ~ 0xff
  return h * PRIME
end

local function seed(chapter, position, cue)
  local h = OFFSET
  h = eat(h, chapter)
  h = eat(h, tostring(position))
  h = eat(h, cue.kind)
  for _, tag in ipairs(cue.tags or {}) do
    h = eat(h, tag)
  end
  for _, tag in ipairs(cue.negative_tags or {}) do
    h = eat(h, tag)
  end
  return h
end

-- An unsigned 64-bit modulo for a Lua integer, which is signed.
local function umod(x, n)
  local lo = x & 0xffffffff
  local hi = (x >> 32) & 0xffffffff
  return ((hi % n) * (TWO32 % n) + (lo % n)) % n
end

local function contains(list, item)
  for _, value in ipairs(list) do
    if value == item then
      return true
    end
  end
  return false
end

local function matches(entries, cue, recent, window)
  local best = 0
  local found = {}
  local tags = cue.tags or {}
  local negative = cue.negative_tags or {}
  for _, entry in ipairs(entries) do
    local entry_tags = entry.tags or {}
    local entry_negative = entry.negative_tags or {}
    if entry.mode == cue.kind and #(entry.files or {}) > 0 then
      local blocked = false
      for _, tag in ipairs(entry_tags) do
        if contains(negative, tag) then
          blocked = true
          break
        end
      end
      if not blocked then
        for _, tag in ipairs(entry_negative) do
          if contains(tags, tag) then
            blocked = true
            break
          end
        end
      end
      if not blocked then
        local shared = 0
        for _, tag in ipairs(entry_tags) do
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
            found[#found + 1] = entry
          end
        end
      end
    end
  end
  if window > 0 and #recent > 0 then
    local first = #recent - window + 1
    if first < 1 then
      first = 1
    end
    local kept = {}
    for _, entry in ipairs(found) do
      local seen = false
      for i = first, #recent do
        if recent[i] == entry.id then
          seen = true
          break
        end
      end
      if not seen then
        kept[#kept + 1] = entry
      end
    end
    if #kept > 0 then
      return kept
    end
  end
  return found
end

local function choose(entries, chapter, position, cue, recent, window, avoid)
  local avoided = {
    kind = cue.kind,
    tags = cue.tags or {},
    negative_tags = {},
  }
  for _, tag in ipairs(cue.negative_tags or {}) do
    avoided.negative_tags[#avoided.negative_tags + 1] = tag
  end
  for _, tag in ipairs(avoid) do
    if not contains(avoided.negative_tags, tag) then
      avoided.negative_tags[#avoided.negative_tags + 1] = tag
    end
  end
  local candidates = matches(entries, avoided, recent, window)
  if #candidates == 0 then
    candidates = matches(entries, cue, recent, window)
  end
  if #candidates == 0 then
    return nil
  end
  local s = seed(chapter, position, cue)
  local entry = candidates[umod(s, #candidates) + 1]
  local roll = (s * ROLL_PRIME) >> 33
  local file = entry.files[(roll % #entry.files) + 1]
  return entry, file
end

return {
  point = "render.sound",
  summary = "Pick one sound file for each cue from the sound pool.",
  tags = { "render", "sound" },
  program = function(ctx, input, extra)
    local chapter = ctx.step.id
    if chapter == nil then
      error("render.sound runs on a chapter")
    end
    if type(input) ~= "table" then
      error("render.sound has no SoundCues")
    end
    if input.chapter ~= chapter then
      error("SoundCues names chapter " .. tostring(input.chapter) .. ", not " .. chapter)
    end
    local settings = type(ctx.settings) == "table" and ctx.settings.sound or {}
    if type(settings) ~= "table" then
      settings = {}
    end
    local window = 3
    if math.type(settings.variety_window) == "integer" and settings.variety_window >= 0 then
      window = settings.variety_window
    end
    local avoid = {}
    if type(settings.negative_tags) == "table" then
      for _, tag in ipairs(settings.negative_tags) do
        if type(tag) == "string" then
          avoid[#avoid + 1] = tag
        end
      end
    end
    local entries = type(extra) == "table" and extra.entries or {}
    local recent = {}
    local takes = {}
    for at, cue in ipairs(input.cues or {}) do
      local entry, file = choose(entries, chapter, at, cue, recent, window, avoid)
      if entry == nil then
        return {
          error = {
            code = "unmatched_cue",
            why = "cue " .. tostring(at) .. " matches no sound",
          },
        }
      end
      recent[#recent + 1] = entry.id
      takes[#takes + 1] = {
        file = file,
        level = cue.level or entry.level or 1.0,
        hold = cue.hold or entry.hold,
      }
    end
    return { takes = takes }
  end,
}
