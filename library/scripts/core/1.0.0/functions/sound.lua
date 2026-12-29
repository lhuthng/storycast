-- The sound step: cues for a chapter, from the pack's cue tags.
local KINDS = { bed = true, hit = true, music = true }

local function vocab_tags(ctx)
  local cue = ((ctx.vocab or {}).cue) or {}
  if cue.all and cue.all.tags then
    return cue.all.tags
  end
  local all = {}
  local seen = {}
  for _, kind in ipairs({ "bed", "hit", "music" }) do
    local entry = cue[kind] or {}
    for _, tag in ipairs(entry.tags or {}) do
      if not seen[tag] then
        seen[tag] = true
        all[#all + 1] = tag
      end
    end
  end
  return all
end

local function kind_tags(cue, kind)
  local entry = cue[kind] or {}
  return entry.tags or {}
end

local function line_texts(ctx)
  local map = {}
  local parts = ((ctx.input or {}).StagedPart) or {}
  for _, part in ipairs(parts) do
    for _, line in ipairs(part.lines or {}) do
      map[line.id] = line.text or ""
    end
  end
  return map
end

local function speakable_cp(cp)
  if (cp >= 48 and cp <= 57) or (cp >= 65 and cp <= 90) or (cp >= 97 and cp <= 122) then
    return true
  end
  return cp >= 0xC0
    and not (cp >= 0x2000 and cp <= 0x206F)
    and not (cp >= 0x2190 and cp <= 0x27BF)
    and not (cp >= 0x3000 and cp <= 0x303F)
    and not (cp >= 0xFE00 and cp <= 0xFE0F)
    and not (cp >= 0xFF01 and cp <= 0xFF0F)
    and not (cp >= 0xFF1A and cp <= 0xFF20)
    and not (cp >= 0xFF3B and cp <= 0xFF40)
    and not (cp >= 0xFF5B and cp <= 0xFF65)
    and not (cp >= 0x1F000 and cp <= 0x1FAFF)
end

local function is_space(cp)
  return cp == 32 or cp == 9 or cp == 10 or cp == 13
end

local function is_trailing_punct(cp)
  return cp == 44 or cp == 46 or cp == 59 or cp == 58 or cp == 33 or cp == 63
    or cp == 41 or cp == 93 or cp == 0x201D or cp == 0x2019 or cp == 0x2014
    or cp == 0x2013 or cp == 0x2026
end

-- Splits a line's text into its verbatim prose and its <cN> placements.
local function analyze(text)
  local chars = {}
  for _, cp in utf8.codes(text) do
    chars[#chars + 1] = cp
  end
  local out = {}
  local raw = {}
  local i = 1
  local n = #chars
  while i <= n do
    if chars[i] == 60 and i + 1 <= n and chars[i + 1] == 99 then
      local j = i + 2
      local num = 0
      local digits = 0
      while j <= n and chars[j] >= 48 and chars[j] <= 57 do
        num = num * 10 + (chars[j] - 48)
        digits = digits + 1
        j = j + 1
      end
      if digits > 0 and j <= n and chars[j] == 62 then
        raw[#raw + 1] = { cue = num, at = #out }
        i = j + 1
      else
        out[#out + 1] = chars[i]
        i = i + 1
      end
    else
      out[#out + 1] = chars[i]
      i = i + 1
    end
  end

  local keep = {}
  for k = 1, #out do
    keep[k] = true
  end
  local pinned = {}
  for _, marker in ipairs(raw) do
    local off = marker.at
    local leading = true
    for k = 1, off do
      if speakable_cp(out[k]) then
        leading = false
        break
      end
    end
    local trailing = true
    for k = off + 1, #out do
      if speakable_cp(out[k]) then
        trailing = false
        break
      end
    end
    local pos = false
    if leading then
      pos = "start"
      local k = off + 1
      while k <= #out and is_space(out[k]) do
        keep[k] = false
        k = k + 1
      end
    elseif trailing then
      pos = "end"
      local k = off
      while k >= 1 and is_space(out[k]) do
        keep[k] = false
        k = k - 1
      end
    else
      local left = off >= 1 and out[off] or nil
      local right = off + 1 <= #out and out[off + 1] or nil
      if left and right and is_space(left) and is_space(right) then
        keep[off + 1] = false
      elseif left and right and is_space(left) and is_trailing_punct(right) then
        -- Drop a space introduced only to separate <cN> from following punctuation.
        keep[off] = false
      end
    end
    pinned[#pinned + 1] = { cue = marker.cue, at = off, pos = pos }
  end

  local kept = {}
  local before = {}
  for k = 1, #out do
    if keep[k] then
      kept[#kept + 1] = out[k]
    end
    before[k] = #kept
  end
  local char_len = #kept
  local markers = {}
  for _, marker in ipairs(pinned) do
    local pos = marker.pos
    if pos == false then
      local off = marker.at == 0 and 0 or before[marker.at]
      if off <= 0 then
        pos = "start"
      elseif off >= char_len then
        pos = "end"
      else
        pos = off
      end
    end
    local offset = pos
    if pos == "start" then
      offset = 0
    elseif pos == "end" then
      offset = char_len
    end
    markers[#markers + 1] = { cue = marker.cue, pos = pos, offset = offset }
  end
  local stripped = ""
  if #kept > 0 then
    stripped = utf8.char(table.unpack(kept))
  end
  return stripped, markers
end

local function kind_entries(cue, kind)
  local entries = (cue[kind] or {}).entries or {}
  local lines = {}
  for _, entry in ipairs(entries) do
    if type(entry) == "table" and type(entry.id) == "string" then
      local tags = {}
      for _, tag in ipairs(entry.tags or {}) do
        if type(tag) == "string" then
          tags[#tags + 1] = tag
        end
      end
      if #tags > 0 then
        lines[#lines + 1] = "  - " .. entry.id .. ": " .. table.concat(tags, ", ")
      end
    end
  end
  return lines
end

local function prompt(ctx)
  local cue = ((ctx.vocab or {}).cue) or {}
  local lines = {}
  for _, kind in ipairs({ "bed", "hit", "music" }) do
    local entries = kind_entries(cue, kind)
    if #entries > 0 then
      lines[#lines + 1] = "- " .. kind .. ":"
      for _, line in ipairs(entries) do
        lines[#lines + 1] = line
      end
    else
      lines[#lines + 1] = "- " .. kind .. ": " .. table.concat(kind_tags(cue, kind), ", ")
    end
  end
  local sound = (ctx.settings or {}).sound or {}
  local avoid = sound.negative_tags or {}
  local avoid_text = "No workspace avoid tags."
  if #avoid > 0 then
    avoid_text = "Avoid these unless the scene needs them: " .. table.concat(avoid, ", ") .. "."
  end
  local window = sound.variety_window
  if window == nil then window = 3 end
  local window_text = "A sound used in the last " .. tostring(window)
    .. " cues is avoided when another fits."
  return {
    {
      name = "how",
      order = 10,
      text = [[
Choose the chapter's sound cues: music under a stretch, beds that open a place, and hit effects at the line where a sound happens.
Answer with one JSON value and nothing else, matching this shape:
{"cues": [{"id": 1, "kind": "music", "tags": ["..."], "at": "start"}, {"id": 2, "kind": "hit", "tags": ["..."]}], "lines": [{"id": "<line id>", "text": "He drew his sword <c2> and struck."}]}
Optional cue fields: "negative_tags": ["..."], "hold": 0.5, "level": 0.8 (omit unless they matter).
Give each cue a unique id number starting at 1.
- Chapter-level cues (opening/closing bed or music): set "at" to "start" or "end", and do NOT put <cN> in "lines".
- All other cues (hits, mid-chapter beds/music): OMIT "at", and place <cN> (where N is its id) inline inside one line's text in "lines". List ONLY lines that carry at least one <cN>.
In the user message each staged line is shown as [its id] followed by its text.
A line in lines must keep the staged line's words verbatim apart from the <cN> markers; never rewrite, add or drop words.
Use only tags from the lists below.
Narration action hits go mid-line at a clause or action boundary where the sound happens: a knock, a door or lid opening or shutting, footsteps, a fall, a crash, a blade, an impact, an object moving, magic, or a pop-up appearing.
Short or continuous dialogue puts <cN> at the start or end of the line; place it mid-dialogue only at an interruption or pause.
Use one or two tags that name the sound itself; two is best, and never more than four. Take all tags from one sound's tag list so they describe the same sound. Do not add unrelated scene tags to a hit.
Do not skip a staged sound. A quiet conversation needs no hits, but a line that stages a sound needs a hit.
]],
    },
    {
      name = "tags",
      order = 20,
      text = "Cue sounds by kind, each as id: tags. Pick tags from one sound:\n"
        .. table.concat(lines, "\n") .. "\n" .. avoid_text
        .. "\n" .. window_text,
    },
  }
end

local function cue_id(value)
  if type(value) == "number" then
    if value >= 1 and value == math.floor(value) then
      return value
    end
  elseif type(value) == "string" and value:match("^%d+$") then
    return tonumber(value)
  end
  return nil
end

local function copy_tags(value)
  local list = {}
  if type(value) == "table" then
    for _, tag in ipairs(value) do
      list[#list + 1] = tag
    end
  end
  return list
end

local function is_list(value)
  return type(value) == "table" and (value[1] ~= nil or next(value) == nil)
end

local function normalize_prose(s)
  -- Normalize smart quotes, dashes, ellipses, and whitespace for minor LLM drift checks.
  s = s:gsub("\226\128\156", '"'):gsub("\226\128\157", '"')
  s = s:gsub("\226\128\152", "'"):gsub("\226\128\153", "'")
  s = s:gsub("\226\128\166", "...")
  s = s:gsub("\226\128\148", "-"):gsub("\226\128\147", "-")
  s = s:gsub("%s+", " "):gsub("^ ", ""):gsub(" $", "")
  return s
end

local function rebuild_line_with_markers(want, markers, stripped_len)
  local cps = {}
  for _, cp in utf8.codes(want) do
    cps[#cps + 1] = cp
  end
  local want_len = #cps
  local inserts = {}
  for _, m in ipairs(markers) do
    local idx
    if m.pos == "start" then
      idx = 0
    elseif m.pos == "end" then
      idx = want_len
    elseif stripped_len > 0 then
      idx = math.floor((m.offset * want_len) / stripped_len + 0.5)
      if idx < 0 then idx = 0 elseif idx > want_len then idx = want_len end
    else
      idx = 0
    end
    inserts[idx] = inserts[idx] or {}
    inserts[idx][#inserts[idx] + 1] = "<c" .. tostring(m.cue) .. ">"
  end
  local out = {}
  if inserts[0] then
    out[#out + 1] = table.concat(inserts[0], " ")
    if want_len > 0 then out[#out + 1] = " " end
  end
  for i = 1, want_len do
    out[#out + 1] = utf8.char(cps[i])
    if inserts[i] then
      if i == want_len then
        out[#out + 1] = " " .. table.concat(inserts[i], " ")
      else
        out[#out + 1] = table.concat(inserts[i], "")
      end
    end
  end
  return table.concat(out)
end

local function post(ctx, raw)
  raw = type(raw) == "table" and raw or {}
  local problems = {}
  local raw_cues = raw.cues
  if not is_list(raw_cues) then
    problems[#problems + 1] = "cues is a list of cues."
    raw_cues = {}
  end
  local raw_lines = raw.lines
  if raw_lines ~= nil and not is_list(raw_lines) then
    problems[#problems + 1] = "lines is a list of cue lines."
    raw_lines = {}
  end
  raw_lines = raw_lines or {}
  local cues = {}
  local by_id = {}
  for i, item in ipairs(raw_cues) do
    item = type(item) == "table" and item or {}
    local id = cue_id(item.id)
    local cue = {
      id = id == nil and item.id or id,
      kind = item.kind,
      tags = copy_tags(item.tags),
      negative_tags = copy_tags(item.negative_tags),
    }
    if type(item.hold) == "number" then
      cue.hold = item.hold
    end
    if type(item.level) == "number" then
      cue.level = item.level
    end
    local via = "inline"
    if item.at ~= nil and item.at ~= "" and item.at ~= "inline" and item.at ~= "line" then
      via = "at"
      if item.at == "start" or item.at == "end" then
        cue.anchor = { at = item.at }
      else
        problems[#problems + 1] = "Cue " .. tostring(i)
          .. ": at is \"start\" or \"end\" (omit at for inline cues)."
      end
    elseif type(item.anchor) == "string" then
      via = "legacy"
      local anchor = item.anchor
      if anchor == "start" or anchor == "end" then
        cue.anchor = { at = anchor }
      elseif anchor:sub(1, 6) == "after:" then
        cue.anchor = { at = "line", line = anchor:sub(7), pos = "end" }
      else
        problems[#problems + 1] = "Cue " .. tostring(i)
          .. ": anchor is \"start\", \"end\" or \"after:<line id>\"."
      end
    elseif type(item.anchor) == "table" then
      via = "legacy"
      cue.anchor = item.anchor
    end
    if id ~= nil then
      if by_id[id] then
        problems[#problems + 1] = "Cue " .. tostring(i) .. ": id " .. tostring(id) .. " is repeated."
      else
        by_id[id] = cue
      end
    elseif via == "inline" then
      problems[#problems + 1] = "Cue " .. tostring(i) .. ": id is a positive integer."
    end
    cue.via = via
    cues[#cues + 1] = cue
  end

  local expected = line_texts(ctx)
  local lines = {}
  local placed = {}
  for _, line in ipairs(raw_lines) do
    line = type(line) == "table" and line or {}
    local lid = line.id
    local text = line.text
    if type(lid) ~= "string" or type(text) ~= "string" then
      problems[#problems + 1] = "A listed line needs an id and text."
    else
      local stripped, markers = analyze(text)
      -- Keep only first valid placement per cue; drop orphan/duplicate markers instead of failing.
      local keep_markers = {}
      local dropped_any = false
      for _, marker in ipairs(markers) do
        local cue = by_id[marker.cue]
        if cue and not placed[marker.cue] then
          placed[marker.cue] = true
          if cue.via ~= "inline" then
            cue.via = "inline"
          end
          keep_markers[#keep_markers + 1] = marker
        else
          dropped_any = true
        end
      end
      -- Ignore context lines that carry no valid cue markers.
      if #keep_markers > 0 then
        local want = expected[lid]
        local final_text = text
        local final_markers = keep_markers
        if want ~= nil and (dropped_any or stripped ~= want) then
          if stripped == want or normalize_prose(stripped) == normalize_prose(want) then
            local stripped_len = utf8.len(stripped) or #stripped
            final_text = rebuild_line_with_markers(want, keep_markers, stripped_len)
            local _, re_markers = analyze(final_text)
            final_markers = re_markers
          end
        end
        lines[#lines + 1] = { id = lid, text = final_text }
        for _, marker in ipairs(final_markers) do
          local cue = by_id[marker.cue]
          if cue then
            cue.anchor = { at = "line", line = lid, pos = marker.pos }
          end
        end
      end
    end
  end
  for i, cue in ipairs(cues) do
    if cue.via == "inline" and cue.anchor == nil then
      local label = cue.id ~= nil and tostring(cue.id) or tostring(i)
      problems[#problems + 1] = "Cue " .. label .. " is not placed with <c" .. label .. ">."
    end
  end
  return { chapter = ctx.step.id, cues = cues, lines = lines, problems = problems }
end

local function gate(ctx, output)
  output = type(output) == "table" and output or {}
  local allowed = {}
  for _, tag in ipairs(vocab_tags(ctx)) do
    allowed[tag] = true
  end
  local lines = line_texts(ctx)
  local cues = output.cues or {}
  local cue_by_id = {}
  for at, cue in ipairs(cues) do
    local where = "Cue " .. tostring(at) .. ": "
    if not KINDS[cue.kind] then
      return {
        action = "retry",
        code = "bad_kind",
        feedback = where .. "kind is \"bed\", \"hit\" or \"music\".",
        why = "a cue kind is not a bed, hit or music",
      }
    end
    if #(cue.tags or {}) == 0 then
      return {
        action = "retry",
        code = "empty_tags",
        feedback = where .. "give at least one tag from the tag lists.",
        why = "a cue has no tags",
      }
    end
    if #(cue.tags or {}) > 4 then
      return {
        action = "retry",
        code = "too_many_tags",
        feedback = where .. "give one to four tags; two is best.",
        why = "a cue has too many tags",
      }
    end
    for _, tag in ipairs(cue.tags or {}) do
      if not allowed[tag] then
        return {
          action = "retry",
          code = "unknown_tag",
          feedback = where .. "tag \"" .. tostring(tag) .. "\" is not in the pack's cue vocabulary.",
          why = "a cue tag is not in the vocabulary",
        }
      end
    end
    for _, tag in ipairs(cue.negative_tags or {}) do
      if not allowed[tag] then
        return {
          action = "retry",
          code = "unknown_tag",
          feedback = where .. "negative tag \"" .. tostring(tag) .. "\" is not in the pack's cue vocabulary.",
          why = "a cue negative tag is not in the vocabulary",
        }
      end
    end
    if cue.id ~= nil then
      cue_by_id[cue.id] = cue
    end
  end
  for _, problem in ipairs(output.problems or {}) do
    return {
      action = "retry",
      code = "bad_placement",
      feedback = problem,
      why = "a sound cue is misplaced",
    }
  end
  for at, cue in ipairs(cues) do
    local where = "Cue " .. tostring(at) .. ": "
    local anchor = cue.anchor or {}
    if anchor.at == "line" or anchor.at == "after" then
      local text = lines[anchor.line]
      if text == nil then
        return {
          action = "retry",
          code = "bad_anchor",
          feedback = where .. "anchor line \"" .. tostring(anchor.line)
            .. "\" is not a line of this chapter.",
          why = "a cue anchor names no line",
        }
      end
      local char_len = utf8.len(text) or #text
      local pos = anchor.pos or "end"
      if pos ~= "start" and pos ~= "end" then
        if type(pos) ~= "number" or pos ~= math.floor(pos)
          or pos <= 0 or pos >= char_len
        then
          return {
            action = "retry",
            code = "bad_anchor",
            feedback = where
              .. "line position is \"start\", \"end\" or a character offset inside the line.",
            why = "a cue line position is out of range",
          }
        end
      end
    elseif anchor.at ~= "start" and anchor.at ~= "end" then
      return {
        action = "retry",
        code = "bad_anchor",
        feedback = where
          .. "anchor is \"start\", \"end\" or a line placement with a position.",
        why = "a cue anchor is unknown",
      }
    end
  end

  local marker_count = {}
  for _, line in ipairs(output.lines or {}) do
    local where = "Line " .. tostring(line.id) .. ": "
    local want = type(line.id) == "string" and lines[line.id] or nil
    if want == nil then
      return {
        action = "retry",
        code = "bad_placement",
        feedback = where .. "not a line of this chapter.",
        why = "a listed line is not in the chapter",
      }
    end
    local text = type(line.text) == "string" and line.text or ""
    local stripped, markers = analyze(text)
    if stripped ~= want then
      return {
        action = "retry",
        code = "text_mismatch",
        feedback = where
          .. "text does not match the staged line verbatim apart from <cN> markers.",
        why = "a cue line rewrote the prose",
      }
    end
    if #markers == 0 then
      return {
        action = "retry",
        code = "no_markers",
        feedback = where .. "list only lines that carry a <cN> marker.",
        why = "a listed line has no cue marker",
      }
    end
    for _, marker in ipairs(markers) do
      marker_count[marker.cue] = (marker_count[marker.cue] or 0) + 1
      local cue = cue_by_id[marker.cue]
      if not cue then
        return {
          action = "retry",
          code = "bad_placement",
          feedback = where .. "marker <c" .. tostring(marker.cue) .. "> names no cue.",
          why = "a cue marker names no cue",
        }
      end
      if cue.via ~= "inline" then
        return {
          action = "retry",
          code = "bad_placement",
          feedback = where .. "cue " .. tostring(marker.cue)
            .. " has both an anchor and <c" .. tostring(marker.cue) .. ">.",
          why = "a cue is anchored twice",
        }
      end
      local anchor = cue.anchor or {}
      if anchor.at ~= "line" or anchor.line ~= line.id or anchor.pos ~= marker.pos then
        return {
          action = "retry",
          code = "bad_placement",
          feedback = where .. "cue " .. tostring(marker.cue)
            .. " does not land where its marker sits.",
          why = "a cue placement does not match its marker",
        }
      end
    end
  end
  for at, cue in ipairs(cues) do
    local count = marker_count[cue.id] or 0
    if cue.via == "inline" then
      if count == 0 then
        return {
          action = "retry",
          code = "bad_placement",
          feedback = "Cue " .. tostring(at) .. ": no <c" .. tostring(cue.id)
            .. "> placement in any line.",
          why = "a cue is not placed",
        }
      elseif count > 1 then
        return {
          action = "retry",
          code = "bad_placement",
          feedback = "Cue " .. tostring(at) .. ": placed " .. tostring(count)
            .. " times, not once.",
          why = "a cue is placed more than once",
        }
      end
    elseif count > 0 then
      return {
        action = "retry",
        code = "bad_placement",
        feedback = "Cue " .. tostring(at) .. ": an anchored cue has a <c"
          .. tostring(cue.id) .. "> placement.",
        why = "a cue is anchored twice",
      }
    end
  end
  return { action = "next" }
end

return {
  point = "digest.sound",
  summary = "Plan ambient bed, hit, and music cues for a chapter from bound sound pack tags.",
  prompt = prompt,
  post = post,
  gate = gate,
}
