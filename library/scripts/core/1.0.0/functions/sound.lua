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

local function lines_of(ctx)
  local set = {}
  local parts = ((ctx.input or {}).StagedPart) or {}
  for _, part in ipairs(parts) do
    for _, line in ipairs(part.lines or {}) do
      set[line.id] = true
    end
  end
  return set
end

local function prompt(ctx)
  local cue = ((ctx.vocab or {}).cue) or {}
  local lines = {}
  for _, kind in ipairs({ "bed", "hit", "music" }) do
    lines[#lines + 1] = "- " .. kind .. ": " .. table.concat(kind_tags(cue, kind), ", ")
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
Answer with one JSON value: {"cues": [{"anchor": "start" | "end" | "after:<line id>", "kind": "bed" | "hit" | "music", "tags": ["..."], "negative_tags": ["..."], "hold": 0.5, "level": 0.8}]} and nothing else.
Use only tags from the lists below; omit hold and level unless they matter.
Each cue's anchor is "start", "end", or "after:<line id>" naming a line id from the staged lines.
Hits are the chapter's sound effects. Put a hit at "after:<line id>" right after the line that stages a concrete sound: a knock, a door or lid opening or shutting, footsteps, a fall, a crash, a blade, an impact, an object moving, magic, or a pop-up appearing.
Use one or two tags that name the sound itself. Do not add unrelated scene tags to a hit.
Do not skip a staged sound. A quiet conversation needs no hits, but a line that stages a sound needs a hit.
]],
    },
    {
      name = "tags",
      order = 20,
      text = "Cue tags by kind:\n" .. table.concat(lines, "\n") .. "\n" .. avoid_text
        .. "\n" .. window_text,
    },
  }
end

local function post(ctx, raw)
  local cues = {}
  for _, item in ipairs((raw or {}).cues or {}) do
    local anchor = item.anchor
    if type(anchor) == "string" then
      if anchor == "start" then
        anchor = { at = "start" }
      elseif anchor == "end" then
        anchor = { at = "end" }
      elseif anchor:sub(1, 6) == "after:" then
        anchor = { at = "after", line = anchor:sub(7) }
      end
    end
    local tags = {}
    for _, tag in ipairs(item.tags or {}) do
      tags[#tags + 1] = tag
    end
    local negative = {}
    for _, tag in ipairs(item.negative_tags or {}) do
      negative[#negative + 1] = tag
    end
    local cue = {
      anchor = anchor,
      kind = item.kind,
      tags = tags,
      negative_tags = negative,
    }
    if type(item.hold) == "number" then
      cue.hold = item.hold
    end
    if type(item.level) == "number" then
      cue.level = item.level
    end
    cues[#cues + 1] = cue
  end
  return { chapter = ctx.step.id, cues = cues }
end

local function gate(ctx, output)
  local allowed = {}
  for _, tag in ipairs(vocab_tags(ctx)) do
    allowed[tag] = true
  end
  local lines = lines_of(ctx)
  for at, cue in ipairs((output or {}).cues or {}) do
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
    local anchor = cue.anchor or {}
    if anchor.at == "after" then
      if not lines[anchor.line] then
        return {
          action = "retry",
          code = "bad_anchor",
          feedback = where .. "anchor line \"" .. tostring(anchor.line) .. "\" is not a line of this chapter.",
          why = "a cue anchor names no line",
        }
      end
    elseif anchor.at ~= "start" and anchor.at ~= "end" then
      return {
        action = "retry",
        code = "bad_anchor",
        feedback = where .. "anchor is \"start\", \"end\" or \"after:<line id>\".",
        why = "a cue anchor is unknown",
      }
    end
  end
  return { action = "next" }
end

return {
  point = "digest.sound",
  prompt = prompt,
  post = post,
  gate = gate,
}
