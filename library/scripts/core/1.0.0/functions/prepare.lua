-- The digest.prepare step: each part's text becomes events with ids numbered
-- across the chapter.

local function byte_len(cp)
  if cp < 0x80 then
    return 1
  elseif cp < 0x800 then
    return 2
  elseif cp < 0x10000 then
    return 3
  else
    return 4
  end
end

local function is_space(cp)
  return cp == 32
    or (cp >= 9 and cp <= 13)
    or cp == 0x85
    or cp == 0xA0
    or cp == 0x1680
    or (cp >= 0x2000 and cp <= 0x200A)
    or cp == 0x2028
    or cp == 0x2029
    or cp == 0x202F
    or cp == 0x205F
    or cp == 0x3000
end

local function is_alnum(cp)
  if (cp >= 48 and cp <= 57) or (cp >= 65 and cp <= 90) or (cp >= 97 and cp <= 122) then
    return true
  end
  if cp < 0x80 or is_space(cp) then
    return false
  end
  return cp ~= 0xAB
    and cp ~= 0xBB
    and cp ~= 0x2013
    and cp ~= 0x2014
    and cp ~= 0x2018
    and cp ~= 0x2019
    and cp ~= 0x201C
    and cp ~= 0x201D
    and cp ~= 0x2026
    and cp ~= 0x3001
    and cp ~= 0x3002
end

local function chars(text)
  local list = {}
  for pos, cp in utf8.codes(text) do
    list[#list + 1] = { pos = pos - 1, cp = cp }
  end
  return list
end

local function opener(cs, at)
  local ch = cs[at].cp
  local next_cp = cs[at + 1] and cs[at + 1].cp
  if ch == 0x201C then
    return 0x201D, "dialogue"
  elseif ch == 34 then
    return 34, "dialogue"
  elseif ch == 0x2018 then
    return 0x2019, "thought"
  elseif ch == 0xAB then
    return 0xBB, "dialogue"
  elseif ch == 39 then
    local prev = cs[at - 1] and cs[at - 1].cp
    local starts = (prev == nil or not is_alnum(prev))
      and next_cp ~= nil
      and not is_space(next_cp)
    if starts then
      return 39, "thought"
    end
  end
  return nil
end

local function closes(cs, at, close)
  if close ~= 39 then
    return true
  end
  local next_cp = cs[at + 1] and cs[at + 1].cp
  return next_cp == nil or not is_alnum(next_cp)
end

local function split(text, chapter, first)
  local cs = chars(text)
  local n = #cs
  local len = #text
  local ranges = {}
  local next_id = first
  local at_i = 1
  local at_byte = 0
  while at_i <= n do
    local start = at_byte
    local p = at_i
    while p <= n and is_space(cs[p].cp) do
      p = p + 1
    end
    if p > n then
      if #ranges > 0 then
        ranges[#ranges].to = len
      end
      break
    end
    local pos_byte = cs[p].pos
    local close, kind = opener(cs, p)
    if close then
      local end_i = nil
      for q = p + 1, n do
        if cs[q].cp == close and closes(cs, q, close) then
          end_i = q
          break
        end
      end
      local to = len
      if end_i then
        to = cs[end_i].pos + byte_len(cs[end_i].cp)
      end
      ranges[#ranges + 1] = { from = start, to = to, kind = kind }
      at_byte = to
      if end_i then
        at_i = end_i + 1
      else
        at_i = n + 1
      end
    else
      local to = len
      local next_i = n + 1
      for q = p + 1, n do
        if opener(cs, q) then
          local r = q - 1
          while r >= p and is_space(cs[r].cp) do
            r = r - 1
          end
          if r >= p then
            to = cs[r].pos + byte_len(cs[r].cp)
          else
            to = pos_byte
          end
          if to < pos_byte then
            to = pos_byte
          end
          next_i = r + 1
          break
        end
      end
      if to > start then
        ranges[#ranges + 1] = { from = start, to = to, kind = "narration" }
        at_byte = to
        at_i = next_i
      else
        at_byte = pos_byte
        at_i = p
      end
    end
  end
  local events = {}
  for _, range in ipairs(ranges) do
    events[#events + 1] = {
      id = chapter .. ":" .. tostring(next_id),
      kind = range.kind,
      text = text:sub(range.from + 1, range.to),
    }
    next_id = next_id + 1
  end
  return events, next_id
end

return {
  point = "digest.prepare",
  summary = "Cut a chapter's parts into numbered events.",
  tags = { "digest", "text" },
  program = function(ctx, input)
    local chapter = input.chapter or ctx.step.id
    local next_id = 1
    local out = {}
    for _, piece in ipairs(input.pieces or {}) do
      local events
      events, next_id = split(piece.text or "", chapter, next_id)
      out[#out + 1] = { events = events }
    end
    return out
  end,
}
