-- The digest.prepare step: each part's text becomes events with ids numbered
-- across the chapter.

local ABBREVIATIONS = {
  mr = true,
  mrs = true,
  ms = true,
  dr = true,
  st = true,
  prof = true,
  jr = true,
  sr = true,
  vs = true,
  etc = true,
}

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

local function is_letter(cp)
  return (cp >= 65 and cp <= 90) or (cp >= 97 and cp <= 122)
end

local function is_digit(cp)
  return cp >= 48 and cp <= 57
end

local function is_end_mark(cp)
  return cp == 46
    or cp == 33
    or cp == 63
    or cp == 0x2026
    or cp == 0x3002
    or cp == 0xFF01
    or cp == 0xFF0E
    or cp == 0xFF1F
end

local function is_cjk_end(cp)
  return cp == 0x3002 or cp == 0xFF01 or cp == 0xFF1F
end

local function is_closer(cp)
  return cp == 0x201D
    or cp == 0x2019
    or cp == 34
    or cp == 39
    or cp == 0xBB
    or cp == 0x300D
    or cp == 0x300F
    or cp == 41
    or cp == 93
end

local function is_content(cp)
  if (cp >= 48 and cp <= 57) or (cp >= 65 and cp <= 90) or (cp >= 97 and cp <= 122) then
    return true
  end
  return cp >= 0xC0
    and not (cp >= 0x2000 and cp <= 0x206F)
    and not (cp >= 0x2190 and cp <= 0x2BFF)
    and not (cp >= 0x3000 and cp <= 0x303F)
    and not (cp >= 0xFE00 and cp <= 0xFE0F)
    and not (cp >= 0xFF01 and cp <= 0xFF0F)
    and not (cp >= 0xFF1A and cp <= 0xFF20)
    and not (cp >= 0xFF3B and cp <= 0xFF40)
    and not (cp >= 0xFF5B and cp <= 0xFF65)
    and not (cp >= 0x1F000 and cp <= 0x1FAFF)
end

local function has_content(text)
  for _, cp in utf8.codes(text) do
    if is_content(cp) then
      return true
    end
  end
  return false
end

local function chars(text)
  local list = {}
  for pos, cp in utf8.codes(text) do
    list[#list + 1] = { pos = pos - 1, cp = cp }
  end
  return list
end

local function trim(text)
  local list = {}
  for _, cp in utf8.codes(text) do
    list[#list + 1] = cp
  end
  local first, last = 1, #list
  while first <= last and is_space(list[first]) do
    first = first + 1
  end
  while last >= first and is_space(list[last]) do
    last = last - 1
  end
  if first > last then
    return ""
  end
  local out = {}
  for i = first, last do
    out[#out + 1] = utf8.char(list[i])
  end
  return table.concat(out)
end

local function clean_narration(text)
  local list = {}
  for _, cp in utf8.codes(trim(text)) do
    list[#list + 1] = cp
  end
  local at = 1
  while at <= #list and (list[at] == 44 or list[at] == 0xFF0C or is_space(list[at])) do
    at = at + 1
  end
  if at > #list then
    return ""
  end
  local out = {}
  for i = at, #list do
    out[#out + 1] = utf8.char(list[i])
  end
  return table.concat(out)
end

local function lines(text)
  text = text:gsub("\r\n", "\n"):gsub("\r", "\n")
  local out = {}
  local at = 1
  while true do
    local nl = text:find("\n", at, true)
    local line
    if nl then
      line = text:sub(at, nl - 1)
      at = nl + 1
    else
      line = text:sub(at)
    end
    out[#out + 1] = line
    if not nl then
      break
    end
  end
  return out
end

local function word_before(text, cs, at)
  local j = at - 1
  while j >= 1 and is_letter(cs[j].cp) do
    j = j - 1
  end
  if j == at - 1 then
    return ""
  end
  local from = cs[j + 1].pos
  local last = cs[at - 1]
  local to = last.pos + byte_len(last.cp)
  return text:sub(from + 1, to)
end

local function is_abbreviation(text, cs, at)
  if cs[at].cp ~= 46 then
    return false
  end
  if at > 1 and at < #cs and is_digit(cs[at - 1].cp) and is_digit(cs[at + 1].cp) then
    return true
  end
  local word = word_before(text, cs, at)
  if #word == 1 and is_letter(word:byte(1)) then
    return true
  end
  return ABBREVIATIONS[word:lower()] == true
end

local function split_sentences(text)
  local out = {}
  local cs = chars(text)
  local n = #cs
  if n == 0 then
    return out
  end
  local start = 1
  local i = 1
  while i <= n do
    if is_end_mark(cs[i].cp) then
      local j = i
      while j <= n and (is_end_mark(cs[j].cp) or is_closer(cs[j].cp)) do
        j = j + 1
      end
      local k = j
      while k <= n and is_space(cs[k].cp) do
        k = k + 1
      end
      local boundary
      if j > n or k > n then
        boundary = true
      elseif k > j then
        boundary = not is_abbreviation(text, cs, i)
      else
        boundary = is_cjk_end(cs[i].cp)
      end
      if boundary then
        local last = cs[j - 1]
        local from = cs[start].pos
        local to = last.pos + byte_len(last.cp)
        out[#out + 1] = text:sub(from + 1, to)
        start = k
        i = k
      else
        i = j
      end
    else
      i = i + 1
    end
  end
  if start <= n then
    out[#out + 1] = text:sub(cs[start].pos + 1)
  end
  return out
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
  elseif ch == 0x300C then
    return 0x300D, "dialogue"
  elseif ch == 0x300E then
    return 0x300F, "dialogue"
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

local function emit_narration(events, chapter, id, text, range)
  local body = text:sub(range.from + 1, range.to)
  for _, line in ipairs(lines(body)) do
    local trimmed_line = trim(line)
    if trimmed_line ~= "" then
      for _, sentence in ipairs(split_sentences(trimmed_line)) do
        local piece = clean_narration(sentence)
        if piece ~= "" and has_content(piece) then
          events[#events + 1] = {
            id = chapter .. ":" .. tostring(id),
            kind = "narration",
            text = piece,
          }
          id = id + 1
        end
      end
    end
  end
  return id
end

local function emit_quoted(events, chapter, id, text, range)
  local start_byte = range.from + byte_len(range.open)
  local end_byte = range.to
  if range.matched then
    end_byte = range.to - byte_len(range.close)
  end
  if end_byte < start_byte then
    end_byte = start_byte
  end
  local body = text:sub(start_byte + 1, end_byte)
  local wrap_open = utf8.char(range.open)
  local wrap_close = utf8.char(range.close)
  for _, line in ipairs(lines(body)) do
    local trimmed_line = trim(line)
    if trimmed_line ~= "" then
      for _, sentence in ipairs(split_sentences(trimmed_line)) do
        local trimmed_sentence = trim(sentence)
        if trimmed_sentence ~= "" and has_content(trimmed_sentence) then
          events[#events + 1] = {
            id = chapter .. ":" .. tostring(id),
            kind = range.kind,
            text = wrap_open .. trimmed_sentence .. wrap_close,
          }
          id = id + 1
        end
      end
    end
  end
  return id
end

local function raw_ranges(text)
  local cs = chars(text)
  local n = #cs
  local len = #text
  local ranges = {}
  local at_i = 1
  while at_i <= n do
    local p = at_i
    while p <= n and is_space(cs[p].cp) do
      p = p + 1
    end
    if p > n then
      break
    end
    local pos_byte = cs[p].pos
    local close, kind = opener(cs, p)
    if close then
      local end_i = nil
      local stop_i = n + 1
      for q = p + 1, n do
        if cs[q].cp == 10 or cs[q].cp == 13 then
          stop_i = q
          break
        end
        if cs[q].cp == close and closes(cs, q, close) then
          end_i = q
          break
        end
      end
      local to
      if end_i then
        to = cs[end_i].pos + byte_len(cs[end_i].cp)
        at_i = end_i + 1
      else
        local last = stop_i - 1
        while last >= p and is_space(cs[last].cp) do
          last = last - 1
        end
        to = cs[last].pos + byte_len(cs[last].cp)
        at_i = stop_i
      end
      ranges[#ranges + 1] = {
        from = pos_byte,
        to = to,
        kind = kind,
        open = cs[p].cp,
        close = close,
        matched = end_i ~= nil,
      }
    else
      local next_i = n + 1
      local to = len
      for q = p + 1, n do
        if opener(cs, q) then
          local r = q - 1
          while r >= p and is_space(cs[r].cp) do
            r = r - 1
          end
          to = cs[r].pos + byte_len(cs[r].cp)
          next_i = q
          break
        end
      end
      ranges[#ranges + 1] = { from = pos_byte, to = to, kind = "narration" }
      at_i = next_i
    end
  end
  return ranges
end

local function split(text, chapter, first)
  local events = {}
  local id = first
  for _, range in ipairs(raw_ranges(text)) do
    if range.kind == "narration" then
      id = emit_narration(events, chapter, id, text, range)
    else
      id = emit_quoted(events, chapter, id, text, range)
    end
  end
  return events, id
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
