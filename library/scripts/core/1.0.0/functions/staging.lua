-- The staging step: group consecutive events into lines by speaker.
local function key(speaker)
  if type(speaker) ~= "table" then
    return nil
  end
  if speaker.kind == "entity" then
    return "entity:" .. tostring(speaker.id)
  elseif speaker.kind == "narrator" then
    return "narrator"
  elseif speaker.kind == "unnumbered" then
    return "unnumbered:" .. tostring(speaker.n)
  elseif speaker.kind == "anonymous" then
    return "anonymous:" .. tostring(speaker.chapter) .. ":" .. tostring(speaker.n)
  end
  return nil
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

local function chars(text)
  local out = {}
  for ch in (text or ""):gmatch("[%z\1-\127\194-\244][\128-\191]*") do
    out[#out + 1] = ch
  end
  return out
end

local function prompt(ctx)
  return {
    {
      name = "how",
      order = 10,
      text = [[
Group consecutive events into lines by speaker.
Answer with one JSON value: {"lines": [{"sources": ["<event id>", "..."]}], "dropped": [{"event": "<event id>", "reason": "..."}]} and nothing else.
Each line is spoken by ONE speaker: its sources must be consecutive events with the same speaker, as shown before the colon in the user message. Never mix speakers in one line, including narration with dialogue or thought; put each change of speaker in a new line. Keep the events' text unchanged.
Each line must be about one sentence (aim for 220 characters or fewer). Never glue several narration paragraphs or many sentences into one line; when consecutive events are each a full sentence, give each its own line.
Each line may also have "mood": ["..."], and "tokens": [{"class": "...", "phrase": "...", "start": 0, "end": 4, "reason": "..."}]. Omit either field when you do not need it.
Include a token only when you are sure of its exact span. A token's phrase must equal the line's text from start to end; start counts characters from 0 and end is exclusive. Spans must not overlap. If you are not sure, omit tokens or use [].
Say why each dropped event is dropped.
]],
    },
  }
end

local function list_of(value)
  if type(value) == "table" and (value[1] ~= nil or next(value) == nil) then
    return value
  end
  return {}
end

local function post(ctx, raw)
  raw = type(raw) == "table" and raw or {}
  local input = ctx.input or {}
  local part = input.PreparedPart or {}
  local attribution = input.Attribution or {}
  local events = {}
  for _, event in ipairs(part.events or {}) do
    events[event.id] = event
  end
  local speakers = {}
  for _, call in ipairs(attribution.speakers or {}) do
    speakers[call.event] = call.speaker
  end
  local lines = {}
  local dropped = {}
  for _, raw_line in ipairs(list_of(raw.lines)) do
    local line = type(raw_line) == "table" and raw_line or {}
    local sources = {}
    for _, id in ipairs(list_of(line.sources)) do
      sources[#sources + 1] = id
    end
    local offsets = {}
    local at = 0
    for _, id in ipairs(sources) do
      local event = events[id]
      local text = event and (event.text or "") or ""
      local n = #chars(text)
      offsets[id] = { at = at, n = n }
      at = at + n
    end
    for _, id in ipairs(sources) do
      local event = events[id]
      local text = event and (event.text or "") or ""
      if not is_speakable(text) then
        dropped[#dropped + 1] = { event = id, reason = "no speakable content" }
      else
        local mood = {}
        for _, item in ipairs(list_of(line.mood)) do
          mood[#mood + 1] = item
        end
        local tokens = {}
        local span = offsets[id]
        local text_chars = chars(text)
        for _, raw_token in ipairs(list_of(line.tokens)) do
          local token = type(raw_token) == "table" and raw_token or {}
          local start = token.start
          local stop = token["end"]
          local whole = type(start) == "number" and type(stop) == "number"
          if span and whole and start >= span.at and stop <= span.at + span.n then
            local rel_start = start - span.at
            local rel_stop = stop - span.at
            -- Relocate off-by-one token spans when phrase appears verbatim in the line.
            if type(token.phrase) == "string" and #token.phrase > 0 then
              local actual = table.concat(text_chars, "", rel_start + 1, rel_stop)
              if actual ~= token.phrase then
                local bstart = text:find(token.phrase, 1, true)
                if bstart then
                  local prefix = text:sub(1, bstart - 1)
                  local cstart = #chars(prefix)
                  local clen = #chars(token.phrase)
                  rel_start = cstart
                  rel_stop = cstart + clen
                end
              end
            end
            tokens[#tokens + 1] = {
              class = token.class,
              phrase = token.phrase,
              start = rel_start,
              ["end"] = rel_stop,
              reason = token.reason,
            }
          end
        end
        lines[#lines + 1] = {
          id = id,
          sources = { id },
          speaker = speakers[id],
          text = text,
          mood = mood,
          tokens = tokens,
        }
      end
    end
  end
  for _, raw_entry in ipairs(list_of(raw.dropped)) do
    local entry = type(raw_entry) == "table" and raw_entry or {}
    if entry.event ~= nil then
      local reason = entry.reason
      if type(reason) ~= "string" or reason:match("^%s*$") then
        reason = "dropped"
      end
      dropped[#dropped + 1] = { event = entry.event, reason = reason }
    end
  end
  return { part = part.id, lines = lines, dropped = dropped }
end

local function gate(ctx, output)
  local input = ctx.input or {}
  local part = input.PreparedPart or {}
  local events = part.events or {}
  local attribution = input.Attribution or {}
  local speakers = {}
  for _, call in ipairs(attribution.speakers or {}) do
    speakers[call.event] = call.speaker
  end
  for _, line in ipairs(output.lines or {}) do
    local sources = line.sources or {}
    local first = nil
    local conflict = false
    for _, id in ipairs(sources) do
      local who = key(speakers[id])
      if who ~= nil then
        if first == nil then
          first = who
        elseif first ~= who then
          conflict = true
        end
      end
    end
    if conflict then
      local ids = {}
      for _, id in ipairs(sources) do
        local who = key(speakers[id]) or "unknown"
        ids[#ids + 1] = tostring(id) .. " (" .. who .. ")"
      end
      return {
        action = "retry",
        code = "speaker_conflict",
        feedback = "Part " .. tostring(part.id) .. ": events " .. table.concat(ids, ", ")
          .. " have different speakers; split them into separate lines so each line has one speaker.",
        why = "a line's sources have different speakers",
      }
    end
  end
  local position = {}
  for at, event in ipairs(events) do
    position[event.id] = at
  end
  local counts = {}
  local faults = {}
  local seen_fault = {}
  local function fault(id)
    local text = tostring(id)
    if not seen_fault[text] then
      seen_fault[text] = true
      faults[#faults + 1] = text
    end
  end
  local last_end = 0
  for at, line in ipairs(output.lines or {}) do
    local sources = line.sources or {}
    if #sources == 0 then
      fault("line " .. tostring(at))
    end
    local previous = nil
    for _, id in ipairs(sources) do
      counts[id] = (counts[id] or 0) + 1
      local pos = position[id]
      if pos == nil then
        fault(id)
      else
        if previous == nil and pos <= last_end then
          fault(id)
        end
        if previous ~= nil and pos ~= previous + 1 then
          fault(id)
        end
        previous = pos
        last_end = pos
      end
    end
  end
  for _, entry in ipairs(output.dropped or {}) do
    local id = entry.event
    counts[id] = (counts[id] or 0) + 1
    if position[id] == nil then
      fault(id)
    end
  end
  for _, event in ipairs(events) do
    local count = counts[event.id] or 0
    if count == 0 then
      fault(event.id)
    elseif count > 1 then
      fault(event.id)
    end
  end
  if #faults > 0 then
    return {
      action = "retry",
      code = "cover",
      feedback = "Name every event once, in part order, with each line's sources consecutive; events at fault: "
        .. table.concat(faults, ", ") .. ".",
      why = "the lines and dropped do not cover every event once",
    }
  end
  for _, entry in ipairs(output.dropped or {}) do
    if type(entry.reason) ~= "string" or entry.reason:match("^%s*$") then
      return {
        action = "retry",
        code = "dropped_reason",
        feedback = "Say why an event is dropped.",
        why = "a dropped event has no reason",
      }
    end
  end
  for at, line in ipairs(output.lines or {}) do
    local text_chars = chars(line.text)
    local spans = {}
    for ti, token in ipairs(line.tokens or {}) do
      local start = token.start
      local stop = token["end"]
      local whole = type(start) == "number" and type(stop) == "number"
        and start % 1 == 0 and stop % 1 == 0
      local in_range = whole and start >= 0 and stop > start and stop <= #text_chars
      local actual = nil
      if in_range then
        local phrase = {}
        for pos = start + 1, stop do
          phrase[#phrase + 1] = text_chars[pos]
        end
        actual = table.concat(phrase)
      end
      if not in_range then
        return {
          action = "retry",
          code = "bad_tokens",
          feedback = "Line " .. tostring(at) .. " (" .. tostring(line.id) .. ", "
            .. tostring(#text_chars) .. " characters): token " .. tostring(ti)
            .. " has start=" .. tostring(start) .. " and end=" .. tostring(stop)
            .. ". Use whole character offsets with 0 <= start < end <= "
            .. tostring(#text_chars) .. ", or omit tokens.",
          why = "a token span is not inside the line",
        }
      end
      if actual ~= token.phrase then
        return {
          action = "retry",
          code = "bad_tokens",
          feedback = "Line " .. tostring(at) .. " (" .. tostring(line.id) .. ", "
            .. tostring(#text_chars) .. " characters): token " .. tostring(ti)
            .. " says phrase \"" .. tostring(token.phrase) .. "\" at " .. tostring(start)
            .. ".." .. tostring(stop) .. ", but that span is \"" .. actual
            .. "\". Set phrase to the exact span text, or omit tokens.",
          why = "a token phrase is not at its span in the line",
        }
      end
      for _, other in ipairs(spans) do
        if start < other[2] and other[1] < stop then
          return {
            action = "retry",
            code = "bad_tokens",
            feedback = "Line " .. tostring(at) .. " (" .. tostring(line.id) .. "): token "
              .. tostring(ti) .. " at " .. tostring(start) .. ".." .. tostring(stop)
              .. " overlaps token " .. tostring(other[3]) .. " at " .. tostring(other[1])
              .. ".." .. tostring(other[2]) .. ". Keep spans disjoint, or omit tokens.",
            why = "two token spans overlap",
          }
        end
      end
      spans[#spans + 1] = { start, stop, ti }
    end
  end
  return { action = "next" }
end

return {
  point = "digest.staging",
  summary = "Group consecutive events into spoken lines by speaker and attach delivery moods.",
  prompt = prompt,
  post = post,
  gate = gate,
}
