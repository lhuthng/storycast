-- The crawl.clean step: entities decoded, paragraphs split and trimmed,
-- spacing marks dropped, spaced runs of end marks folded.

local NAMED = {
  { "&nbsp;", " " },
  { "&quot;", '"' },
  { "&apos;", "'" },
  { "&lt;", "<" },
  { "&gt;", ">" },
  { "&amp;", "&" },
}

local function encode(code)
  if code > 0x10FFFF or (code >= 0xD800 and code <= 0xDFFF) then
    return nil
  end
  return utf8.char(code)
end

local function numeric(tail)
  local semi = tail:find(";", 1, true)
  if not semi or semi > 10 then
    return nil
  end
  local body = tail:sub(1, semi - 1)
  local code
  local hex = body:match("^&#[xX](%x+)$")
  if hex then
    code = tonumber(hex, 16)
  else
    local dec = body:match("^&#(%d+)$")
    if not dec then
      return nil
    end
    code = tonumber(dec, 10)
  end
  if not code then
    return nil
  end
  local char = encode(code)
  if not char then
    return nil
  end
  return char, semi
end

local function decode(text)
  if not text:find("&", 1, true) then
    return text
  end
  local out = {}
  local at = 1
  while at <= #text do
    local found = text:find("&", at, true)
    if not found then
      out[#out + 1] = text:sub(at)
      break
    end
    if found > at then
      out[#out + 1] = text:sub(at, found - 1)
    end
    local tail = text:sub(found)
    local matched, width
    for _, pair in ipairs(NAMED) do
      if tail:sub(1, #pair[1]) == pair[1] then
        matched, width = pair[2], #pair[1]
        break
      end
    end
    if not matched then
      matched, width = numeric(tail)
    end
    if matched then
      out[#out + 1] = matched
      at = found + width
    else
      out[#out + 1] = "&"
      at = found + 1
    end
  end
  return table.concat(out)
end

local function is_space(c)
  return c == 32
    or (c >= 9 and c <= 13)
    or c == 0x85
    or c == 0xA0
    or c == 0x1680
    or (c >= 0x2000 and c <= 0x200A)
    or c == 0x2028
    or c == 0x2029
    or c == 0x202F
    or c == 0x205F
    or c == 0x3000
end

local function is_end_mark(c)
  return c == 46 or c == 33 or c == 63 or c == 0x2026
end

local function is_superscript(c)
  return c == 0xB9
    or c == 0xB2
    or c == 0xB3
    or c == 0x2070
    or (c >= 0x2074 and c <= 0x2079)
end

local function is_decorative(c)
  return c == 0xAD
    or (c >= 0x200B and c <= 0x200D)
    or c == 0x2060
    or c == 0xFEFF
    or c == 0x305
    or (c >= 0x332 and c <= 0x338)
    or is_superscript(c)
end

local BRACKETS = {
  [0x300C] = 0x201C,
  [0x300E] = 0x201C,
  [0x300D] = 0x201D,
  [0x300F] = 0x201D,
}

local function cps(text)
  local list = {}
  for _, c in utf8.codes(text) do
    list[#list + 1] = c
  end
  return list
end

local function join(list, first, last)
  local out = {}
  for i = first or 1, last or #list do
    local c = list[i]
    if c < 0x80 then
      out[#out + 1] = string.char(c)
    else
      out[#out + 1] = utf8.char(c)
    end
  end
  return table.concat(out)
end

local function trim(list)
  local first, last = 1, #list
  while first <= last and is_space(list[first]) do
    first = first + 1
  end
  while last >= first and is_space(list[last]) do
    last = last - 1
  end
  local out = {}
  for i = first, last do
    out[#out + 1] = list[i]
  end
  return out
end

local function run(list, at)
  local kinds = { list[at] == 46 and 0x2026 or list[at] }
  local marks, spaced, i = 1, false, at + 1
  while true do
    local k, gap = i, false
    while k <= #list and is_space(list[k]) do
      gap = true
      k = k + 1
    end
    local c = list[k]
    if c and is_end_mark(c) then
      spaced = spaced or gap
      local kind = c == 46 and 0x2026 or c
      local seen = false
      for _, found in ipairs(kinds) do
        if found == kind then
          seen = true
        end
      end
      if not seen then
        kinds[#kinds + 1] = kind
      end
      marks = marks + 1
      i = k + 1
    else
      return kinds, marks, i, spaced
    end
  end
end

local function fold(list)
  local out, i = {}, 1
  while i <= #list do
    local c = list[i]
    if not is_end_mark(c) then
      out[#out + 1] = c
      i = i + 1
    else
      local kinds, marks, tail, spaced = run(list, i)
      if marks >= 2 and spaced then
        for _, kind in ipairs(kinds) do
          out[#out + 1] = kind
        end
      else
        for k = i, tail - 1 do
          out[#out + 1] = list[k]
        end
      end
      i = tail
    end
  end
  return out
end

local function tidy(list)
  local out = {}
  for _, c in ipairs(list) do
    if BRACKETS[c] then
      out[#out + 1] = BRACKETS[c]
    elseif not is_decorative(c) then
      out[#out + 1] = c
    end
  end
  return trim(out)
end

local function lines(text)
  local out = {}
  if #text == 0 then
    return out
  end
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
    if line:sub(-1) == "\r" then
      line = line:sub(1, -2)
    end
    out[#out + 1] = line
    if not nl then
      break
    end
  end
  return out
end

local function paragraphs(text)
  local out = {}
  for _, line in ipairs(lines(decode(text))) do
    local list = tidy(fold(trim(cps(line))))
    if #list > 0 then
      local spacing = true
      for _, c in ipairs(list) do
        if not (is_end_mark(c) or is_space(c)) then
          spacing = false
          break
        end
      end
      if not spacing then
        out[#out + 1] = join(list)
      end
    end
  end
  return out
end

local function clean(input)
  local title = join(tidy(cps(decode(input.title or ""))))
  local body = paragraphs(input.text or "")
  if title ~= "" and #body > 0 and body[1] == title then
    table.remove(body, 1)
  end
  return {
    chapter = input.chapter,
    title = title,
    language = join(trim(cps(input.language or ""))),
    paragraphs = body,
  }
end

return {
  point = "crawl.clean",
  summary = "Turn a crawler chapter into clean paragraphs.",
  tags = { "crawl", "text" },
  program = function(ctx, input)
    return clean(input or ctx.input)
  end,
}
