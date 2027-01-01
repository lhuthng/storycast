-- The merge.mix step: lays the chapter's speech and cues on the delivered
-- clock, builds the cue sheet, and plans the ffmpeg slices and graphs.

local DEFAULTS = {
  levels = { speech = 1.0, bed = 0.5, hit = 1.6, music = 0.06 },
  line_gap_s = 0.3,
  before = { bed = 1.5, hit = 0.0, music = 0.0 },
  max_before = { bed = 5.0, hit = 3.0, music = 0.0 },
  max_beats = 8,
  speed = 1.0,
  loudness = -16.0,
  peak_db = -1.5,
  fades = {
    voice_s = 0.1,
    bed_in_s = 1.5,
    bed_out_s = 0.3,
    bed_end_s = 3.0,
    music_in_s = 3.0,
    music_out_s = 3.0,
    music_xfade_s = 2.0,
    hit_s = 0.015,
    hit_stop_s = 3.0,
    hit_tail_s = 0.25,
    loop_xfade_s = 0.25,
    oneshot_out_s = 0.4,
  },
  duck = {
    threshold = 0.02,
    ratio = 6.0,
    attack_ms = 20,
    release_ms = 400,
    head_key = 0.0,
  },
  music = { pause_gain = 1.15, ramp_s = 0.6 },
  tail_gain = 0.1,
}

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

local function finite(value)
  return type(value) == "number"
    and value == value
    and value ~= math.huge
    and value ~= -math.huge
end

local function num(value, default)
  if finite(value) then
    return value
  end
  return default
end

local function nonneg(value, default)
  local n = num(value, default)
  if n < 0 then
    return 0.0
  end
  return n
end

local function whole(value, default, cap)
  if math.type(value) == "integer" and value >= 0 then
    if cap and value > cap then
      return cap
    end
    return value
  end
  return default
end

local function table_or_empty(value)
  if type(value) == "table" then
    return value
  end
  return {}
end

local function resolve_mix(settings)
  local raw = type(settings) == "table" and settings.mix or nil
  raw = table_or_empty(raw)
  local levels = table_or_empty(raw.levels)
  local pauses = table_or_empty(raw.pauses)
  local before = table_or_empty(pauses.before)
  local max_before = table_or_empty(pauses.max_before_s)
  local fades = table_or_empty(raw.fades)
  local duck = table_or_empty(raw.duck)
  local music = table_or_empty(raw.music)
  local d = DEFAULTS
  local speed = raw.speed
  if not finite(speed) or speed <= 0 then
    speed = d.speed
  end
  return {
    levels = {
      speech = nonneg(levels.speech, d.levels.speech),
      bed = nonneg(levels.bed, d.levels.bed),
      hit = nonneg(levels.hit, d.levels.hit),
      music = nonneg(levels.music, d.levels.music),
    },
    line_gap_s = nonneg(pauses.line_gap_s, d.line_gap_s),
    before = {
      bed = nonneg(before.bed, d.before.bed),
      hit = nonneg(before.hit, d.before.hit),
      music = nonneg(before.music, d.before.music),
    },
    max_before = {
      bed = nonneg(max_before.bed, d.max_before.bed),
      hit = nonneg(max_before.hit, d.max_before.hit),
      music = nonneg(max_before.music, d.max_before.music),
    },
    max_beats = whole(pauses.max_beats_per_chapter, d.max_beats),
    speed = speed,
    loudness = num(raw.loudness, d.loudness),
    peak_db = num(raw.peak_db, d.peak_db),
    fades = {
      voice_s = nonneg(fades.voice_s, d.fades.voice_s),
      bed_in_s = nonneg(fades.bed_in_s, d.fades.bed_in_s),
      bed_out_s = nonneg(fades.bed_out_s, d.fades.bed_out_s),
      bed_end_s = nonneg(fades.bed_end_s, d.fades.bed_end_s),
      music_in_s = nonneg(fades.music_in_s, d.fades.music_in_s),
      music_out_s = nonneg(fades.music_out_s, d.fades.music_out_s),
      music_xfade_s = nonneg(fades.music_xfade_s, d.fades.music_xfade_s),
      hit_s = nonneg(fades.hit_s, d.fades.hit_s),
      hit_stop_s = nonneg(fades.hit_stop_s, d.fades.hit_stop_s),
      hit_tail_s = nonneg(fades.hit_tail_s, d.fades.hit_tail_s),
      loop_xfade_s = nonneg(fades.loop_xfade_s, d.fades.loop_xfade_s),
      oneshot_out_s = nonneg(fades.oneshot_out_s, d.fades.oneshot_out_s),
    },
    duck = {
      threshold = num(duck.threshold, d.duck.threshold),
      ratio = num(duck.ratio, d.duck.ratio),
      attack_ms = whole(duck.attack_ms, d.duck.attack_ms, 4294967295),
      release_ms = whole(duck.release_ms, d.duck.release_ms, 4294967295),
      head_key = nonneg(duck.head_key, d.duck.head_key),
    },
    music = {
      pause_gain = nonneg(music.pause_gain, d.music.pause_gain),
      ramp_s = nonneg(music.ramp_s, d.music.ramp_s),
    },
    tail_gain = nonneg(raw.tail_gain, d.tail_gain),
  }
end

local function playable_length(take)
  if type(take) ~= "table" then
    return 0.0
  end
  local clip = type(take.take) == "table" and take.take.duration or nil
  if not (finite(clip) and clip > 0) then
    clip = nil
  end
  local hold = take.hold
  if not (finite(hold) and hold > 0) then
    hold = nil
  end
  if clip ~= nil and hold ~= nil then
    return math.min(clip, hold)
  end
  if clip ~= nil then
    return clip
  end
  if hold ~= nil then
    return hold
  end
  return 0.0
end

local function cue_pause(mix, cue, take)
  local kind = cue.kind
  local floor = mix.before[kind] or 0.0
  local cap = mix.max_before[kind] or 0.0
  if cap <= 0 then
    return floor
  end
  local pause = math.min(playable_length(take), cap)
  if pause < floor then
    pause = floor
  end
  return pause
end

local function clamp(value, lo, hi)
  if value < lo then
    return lo
  end
  if value > hi then
    return hi
  end
  return value
end

local function display(value)
  if math.type(value) == "integer" then
    return string.format("%d", value)
  end
  return string.format("%.14g", value)
end

local function music_expr(base, lift, ramp, pauses)
  local expr = string.format("%.6f", base)
  local d = lift - base
  if math.abs(d) < 1e-9 or ramp <= 0 then
    return expr
  end
  for _, pause in ipairs(pauses) do
    expr = expr .. string.format(
      " + %.6f*clip((t-%.3f)/%.3f,0,1) - %.6f*clip((t-%.3f)/%.3f,0,1)",
      d, pause[1], ramp, d, pause[2], ramp
    )
  end
  return expr
end

local function music_gain_filter(base, pause_gain, ramp, pauses)
  local expr = music_expr(base, base * pause_gain, ramp, pauses)
  if string.find(expr, "clip(", 1, true) then
    return string.format("volume=volume='%s':eval=frame", expr)
  end
  return "volume=" .. expr
end

local function loop_copies(window, clip, xfade)
  if clip <= 0 or window <= clip then
    return nil
  end
  local x = clamp(xfade, 0, clip / 4)
  local step = math.max(clip - x, 1e-6)
  local copies = math.max(2, math.max(1, math.ceil((window - x) / step)))
  return math.tointeger(copies)
end

local function cue_slice_graph(kind, len, clip, looped, gain, fades)
  local head = "[0:a]aresample=48000,aformat=sample_rates=48000:channel_layouts=mono"
  local body = string.format(
    ",atrim=end=%.3f,apad=whole_dur=%.3f,aformat=sample_rates=48000:channel_layouts=mono[out]",
    len, len
  )
  if kind ~= "hit" and clip < len - 1e-6 then
    if looped then
      local copies = loop_copies(len, clip, fades.loop_xfade_s)
      if copies then
        local x = clamp(fades.loop_xfade_s, 0, clip / 4)
        local ins = {}
        for i = 0, copies - 1 do
          ins[#ins + 1] = string.format("[c%d]", i)
        end
        local graph = string.format("%s,asplit=%d%s", head, copies, table.concat(ins))
        local prev = "c0"
        for i = 1, copies - 1 do
          local out = string.format("o%d", i)
          graph = graph
            .. string.format(";[%s][c%d]acrossfade=d=%.3f:c1=tri:c2=tri[%s]", prev, i, x, out)
          prev = out
        end
        return string.format("%s;[%s]%s%s", graph, prev, gain, body)
      end
    else
      local fo = clamp(fades.oneshot_out_s, 0, clip / 2)
      local fade = ""
      if fo > 0 then
        fade = string.format(",areverse,afade=t=in:st=0:d=%.3f,areverse", fo)
      end
      return string.format(
        "%s,%s%s,apad=whole_dur=%.3f,atrim=end=%.3f,aformat=sample_rates=48000:channel_layouts=mono[out]",
        head, gain, fade, len, len
      )
    end
  end
  return string.format("%s,%s%s", head, gain, body)
end

local function mix_graph(title_end, duck, loudness, peak_db)
  local limit = 10 ^ (peak_db / 20)
  local key
  if title_end and title_end > 0 and math.abs(duck.head_key - 1.0) > 1e-9 then
    key = string.format(
      "[keyraw]volume=volume='if(lt(t,%.3f),%.4f,1)':eval=frame[key];",
      title_end, duck.head_key
    )
  else
    key = "[keyraw]anull[key];"
  end
  return string.format(
    "[0:a]asplit=2[vox][keyraw];%s[1:a][2:a]amix=inputs=2:normalize=0[under];"
      .. "[under][key]sidechaincompress=threshold=%s:ratio=%s:attack=%s:release=%s[duck];"
      .. "[vox][duck][3:a]amix=inputs=3:normalize=0[mixed];"
      .. "[mixed]loudnorm=I=%s:TP=%s:LRA=11,alimiter=limit=%.6f:attack=5:release=100:level=0,"
      .. "aformat=sample_rates=48000:channel_layouts=mono[out]",
    key, display(duck.threshold), display(duck.ratio),
    display(duck.attack_ms), display(duck.release_ms),
    display(loudness), display(peak_db), limit
  )
end

local function place_plan(slices, total)
  if #slices == 0 then
    return ""
  end
  local chains = {}
  for i, slice in ipairs(slices) do
    local fi = clamp(slice.fade_in, 0, slice.dur / 2)
    local fo = clamp(slice.fade_out, 0, slice.dur / 2)
    local chain = {}
    if fi > 0 then
      chain[#chain + 1] = string.format("afade=t=in:st=0:d=%.3f", fi)
    end
    if fo > 0 then
      chain[#chain + 1] = string.format(
        "afade=t=out:st=%.3f:d=%.3f", math.max(slice.dur - fo, 0), fo
      )
    end
    local ms = math.floor(math.max(slice.start, 0) * 1000 + 0.5)
    chain[#chain + 1] = string.format("adelay=%d|%d", ms, ms)
    chains[#chains + 1] = string.format(
      "[%d:a]%s[s%d]", i - 1, table.concat(chain, ","), i - 1
    )
  end
  local filter = table.concat(chains, ";")
  if #slices == 1 then
    filter = filter .. string.format(
      ";[s0]apad=whole_dur=%.3f,atrim=end=%.3f,aformat=sample_rates=48000:channel_layouts=mono[out]",
      total, total
    )
  else
    local labels = {}
    for i = 0, #slices - 1 do
      labels[#labels + 1] = string.format("[s%d]", i)
    end
    filter = filter .. string.format(
      ";%samix=inputs=%d:normalize=0,apad=whole_dur=%.3f,atrim=end=%.3f,aformat=sample_rates=48000:channel_layouts=mono[out]",
      table.concat(labels), #slices, total, total
    )
  end
  return filter
end

local function bad(code, why)
  return { error = { code = code, why = why } }
end

local function valid_duration(duration)
  return finite(duration) and duration > 0
end

return {
  point = "merge.mix",
  summary = "Plan a chapter's mix timeline, cue sheet and audio graphs.",
  tags = { "merge", "sound" },
  program = function(ctx, input)
    local chapter = ctx.step.id
    if chapter == nil then
      error("merge.mix runs on a chapter")
    end
    if type(input) ~= "table" then
      return bad("bad_input", "merge.mix has no input")
    end
    local script = input.Script
    if type(script) ~= "table" then
      return bad("bad_input", "merge.mix has no Script")
    end
    if script.chapter ~= chapter then
      return bad(
        "bad_input",
        "Script names chapter " .. tostring(script.chapter) .. ", not " .. chapter
      )
    end
    local takes = input.Takes
    if type(takes) ~= "table" then
      takes = {}
    end
    local sound_takes = input.SoundTakes
    if type(sound_takes) ~= "table" then
      sound_takes = {}
    end
    local lines = script.lines or {}
    local script_cues = script.cues or {}
    local effects = type(input.Effects) == "table" and input.Effects or {}

    local title_present = takes[1] ~= nil and takes[1].id == chapter .. "#title"
    local expected = {}
    if title_present then
      expected[#expected + 1] = chapter .. "#title"
    end
    for _, line in ipairs(lines) do
      if is_speakable(line.text) then
        expected[#expected + 1] = line.id
      end
    end
    if #takes ~= #expected then
      return bad(
        "bad_input",
        string.format("merge.mix has %d speech takes, expected %d", #takes, #expected)
      )
    end
    for i, take in ipairs(takes) do
      local want = expected[i]
      if take.id ~= want then
        return bad(
          "bad_input",
          string.format("speech take %s is out of order, expected %s", tostring(take.id), want)
        )
      end
      if not valid_duration(take.duration) then
        return bad("bad_input", string.format("take %s has no duration", tostring(take.id)))
      end
    end
    if #sound_takes ~= #script_cues then
      return bad(
        "bad_input",
        string.format(
          "merge.mix has %d sound takes for %d cues", #sound_takes, #script_cues
        )
      )
    end
    for i, take in ipairs(sound_takes) do
      local want = chapter .. "#s" .. tostring(i)
      local id = type(take.take) == "table" and take.take.id or nil
      if id ~= want then
        return bad(
          "bad_input",
          string.format("sound take %s is not %s", tostring(id), want)
        )
      end
      local duration = type(take.take) == "table" and take.take.duration or nil
      if not valid_duration(duration) then
        return bad("bad_input", string.format("sound take %s has no duration", want))
      end
    end

    local mix = resolve_mix(ctx.settings)
    local fades = mix.fades
    local title_offset = title_present and 1 or 0
    local line_pos = {}
    local kept_i = 0
    for _, line in ipairs(lines) do
      if is_speakable(line.text) then
        kept_i = kept_i + 1
        line_pos[line.id] = (kept_i - 1) + title_offset
      else
        line_pos[line.id] = kept_i + title_offset
      end
    end
    local beat_for = {}
    for i, cue in ipairs(script_cues) do
      local anchor = cue.anchor or {}
      local at_end = (anchor.at == "line" or anchor.at == "after")
        and (anchor.pos == "end" or anchor.pos == nil)
      if at_end then
        local idx = line_pos[anchor.line]
        if idx ~= nil and idx + 1 < #takes then
          local pause = cue_pause(mix, cue, sound_takes[i])
          if pause > 0 and pause > (beat_for[idx + 1] or 0.0) then
            beat_for[idx + 1] = pause
          end
        end
      end
    end
    local candidates = {}
    for idx, pause in pairs(beat_for) do
      candidates[#candidates + 1] = { pause = pause, idx = idx }
    end
    table.sort(candidates, function(a, b)
      if a.pause ~= b.pause then
        return a.pause > b.pause
      end
      return a.idx < b.idx
    end)
    local beats_by_item = {}
    for i = 1, math.min(#candidates, mix.max_beats) do
      local item = candidates[i]
      beats_by_item[item.idx] = item.pause
    end

    local t = 0.0
    local speech = {}
    local beat_pre = {}
    for i, take in ipairs(takes) do
      if i > 1 then
        local beat = beats_by_item[i - 1] or 0.0
        if beat > 0 then
          local silence = t
          t = t + mix.line_gap_s + beat
          beat_pre[#beat_pre + 1] = { silence, t }
        else
          t = t + mix.line_gap_s
        end
      end
      local start = t
      t = t + take.duration
      speech[i] = { start = start, ["end"] = t, take = take }
    end
    local speed = mix.speed
    for _, item in ipairs(speech) do
      item.start = item.start / speed
      item["end"] = item["end"] / speed
    end
    local speech_end = t / speed
    local title_end = nil
    if title_present then
      title_end = speech[1]["end"]
    end
    local beats = {}
    for _, pair in ipairs(beat_pre) do
      beats[#beats + 1] = { pair[1] / speed, pair[2] / speed }
    end

    local function at_of(anchor, cue_index)
      if anchor.at == "start" then return 0.0 end
      if anchor.at == "end" then return speech_end end
      if anchor.at ~= "line" and anchor.at ~= "after" then return 0.0 end
      local idx = line_pos[anchor.line]
      local item = idx ~= nil and speech[idx + 1] or nil
      if item == nil then return speech_end end
      local pos = anchor.pos or "end"
      if pos == "start" then return item.start end
      if pos == "end" then return item["end"] end
      if type(pos) ~= "number" then return item.start end
      local marks = type(item.take) == "table" and item.take.marks or nil
      local mark = type(marks) == "table" and (marks[tostring(cue_index)] or marks[cue_index]) or nil
      if not finite(mark) then return item.start end
      return math.max(item.start, math.min(item["end"], item.start + mark / speed))
    end

    local ats = {}
    for i, cue in ipairs(script_cues) do
      ats[i] = at_of(cue.anchor or {}, i)
    end
    local cues = {}
    for i, cue in ipairs(script_cues) do
      local take = sound_takes[i]
      local at = ats[i]
      local clip = take.take.duration
      local hold = take.hold
      if not (finite(hold) and hold > 0) then
        hold = nil
      end
      local stopped_by_hold = hold ~= nil and hold < clip
      local natural = clip
      if hold ~= nil then
        natural = math.min(hold, clip)
      end
      local fade_in
      if cue.kind == "bed" then
        fade_in = fades.bed_in_s
      elseif cue.kind == "music" then
        fade_in = fades.music_in_s
      else
        fade_in = fades.hit_s
      end
      local fade_out
      if cue.kind == "bed" then
        fade_out = fades.bed_out_s
      elseif cue.kind == "music" then
        fade_out = fades.music_out_s
      elseif stopped_by_hold then
        fade_out = fades.hit_stop_s
      else
        fade_out = fades.hit_tail_s
      end
      local finish
      if cue.kind == "hit" then
        finish = at + natural
      else
        if hold ~= nil then
          finish = at + hold
        else
          local next_at = nil
          for j = i + 1, #script_cues do
            local other = script_cues[j]
            if other.kind == cue.kind and ats[j] > at + 1e-9 then
              if next_at == nil or ats[j] < next_at then
                next_at = ats[j]
              end
            end
          end
          if next_at ~= nil then
            finish = next_at
          else
            local tail
            if cue.kind == "bed" then
              fade_out = fades.bed_end_s
              tail = fades.bed_end_s
            else
              tail = fades.music_out_s
            end
            finish = math.max(at, speech_end) + tail
          end
        end
      end
      cues[i] = {
        at = at,
        ["end"] = finish,
        play_end = finish,
        fade_in = fade_in,
        fade_out = fade_out,
        tail_from = nil,
        cue = cue,
        take = take,
      }
    end

    local music_indices = {}
    for i, cue in ipairs(cues) do
      if cue.cue.kind == "music" then
        music_indices[#music_indices + 1] = i
      end
    end
    local xfade = fades.music_xfade_s
    local slack = xfade + 1.0
    for pos, i in ipairs(music_indices) do
      local adjacent_prev = false
      if pos > 1 then
        local prev = music_indices[pos - 1]
        local gap = cues[i].at - cues[prev]["end"]
        if gap >= -1e-9 and gap <= slack then
          adjacent_prev = true
          local extended = cues[i].at + xfade
          if extended > cues[prev].play_end then
            cues[prev].play_end = extended
          end
          cues[prev].fade_out = xfade
        end
      end
      if adjacent_prev then
        cues[i].fade_in = xfade
      else
        cues[i].fade_in = fades.music_in_s
      end
      local adjacent_next = false
      if pos < #music_indices then
        local gap = cues[music_indices[pos + 1]].at - cues[i]["end"]
        if gap >= -1e-9 and gap <= slack then
          adjacent_next = true
        end
      end
      if adjacent_next then
        cues[i].fade_out = xfade
      else
        cues[i].fade_out = fades.music_out_s
      end
    end

    local total = speech_end
    for _, cue in ipairs(cues) do
      total = math.max(total, cue["end"], cue.play_end)
    end
    if total <= 0 then
      total = 0.1
    end
    if math.abs(mix.tail_gain - 1.0) > 1e-9 then
      for _, cue in ipairs(cues) do
        if cue.cue.kind == "hit" then
          for _, item in ipairs(speech) do
            if item.start > cue.at + 0.05 - 1e-9 then
              local cut = item.start - cue.at
              if cut < cue["end"] - cue.at - 1e-9 then
                cue.tail_from = math.max(cut, 0.0)
              end
              break
            end
          end
        end
      end
    end

    local timed = {}
    for i, cue in ipairs(cues) do
      timed[#timed + 1] = { at = cue.at, cue = cue.cue, order = i }
    end
    table.sort(timed, function(a, b)
      if a.at ~= b.at then
        return a.at < b.at
      end
      return a.order < b.order
    end)
    local sheet_cues = {}
    for i, item in ipairs(timed) do
      sheet_cues[i] = { at = item.at, cue = item.cue }
    end

    local speech_slices = {}
    local voice_slices = {}
    for i, item in ipairs(speech) do
      local len = math.max(item["end"] - item.start, 0)
      local chain = "aresample=48000,aformat=sample_rates=48000:channel_layouts=mono"
      if math.abs(speed - 1.0) > 1e-9 then
        chain = chain .. string.format(",atempo=%.6f", speed)
      end
      local effect = effects[tostring(item.take.id)]
      local ffmpeg_fx = nil
      local sox_chain = nil
      local tail_s = 0.0
      if type(effect) == "string" and effect ~= "" then
        ffmpeg_fx = effect
        chain = chain .. "," .. effect
      elseif type(effect) == "table" then
        if type(effect.ffmpeg) == "string" and effect.ffmpeg ~= "" then
          ffmpeg_fx = effect.ffmpeg
          chain = chain .. "," .. effect.ffmpeg
        end
        if type(effect.sox) == "string" and effect.sox ~= "" then
          sox_chain = effect.sox
        end
        if finite(effect.tail_s) and effect.tail_s > 0 then
          tail_s = clamp(effect.tail_s, 0.0, 10.0)
        end
      end
      local dur = len + tail_s
      if item.start + dur > total then
        total = item.start + dur
      end
      chain = chain .. string.format(
        ",apad=whole_dur=%.6f,atrim=end=%.6f,asetpts=PTS-STARTPTS", dur, dur
      )
      local slice = {
        start = item.start,
        dur = dur,
        fade_in = fades.voice_s,
        fade_out = fades.voice_s,
        speed = speed,
        hash = item.take.audio.hash,
        chain = chain,
      }
      if ffmpeg_fx ~= nil then
        slice.ffmpeg_fx = ffmpeg_fx
      end
      if sox_chain ~= nil then
        slice.sox = sox_chain
      end
      if tail_s > 0 then
        slice.tail_s = tail_s
      end
      speech_slices[i] = slice
      voice_slices[i] = {
        start = item.start,
        dur = dur,
        fade_in = fades.voice_s,
        fade_out = fades.voice_s,
      }
    end

    local track_slices = { bed = {}, music = {}, hit = {} }
    local cue_slices = {}
    local levels = mix.levels
    for _, cue in ipairs(cues) do
      local len = math.max(cue.play_end - cue.at, 0)
      if len > 0.001 then
        local kind = cue.cue.kind
        local take = cue.take
        local base = (levels[kind] or 0.0) * math.max(take.level or 1.0, 0.0)
        local pauses = {}
        local gain
        if kind == "hit" then
          if cue.tail_from ~= nil then
            gain = string.format(
              "volume=volume='if(lt(t,%.6f),%.6f,%.6f)':eval=frame",
              cue.tail_from, base, base * mix.tail_gain
            )
          else
            gain = string.format("volume=%.6f", base)
          end
        elseif kind == "music" then
          for _, beat in ipairs(beats) do
            local lo = math.max(beat[1], cue.at) - cue.at
            local hi = math.min(beat[2], cue.play_end) - cue.at
            if hi > lo + 1e-9 then
              pauses[#pauses + 1] = { lo, hi }
            end
          end
          gain = music_gain_filter(base, mix.music.pause_gain, mix.music.ramp_s, pauses)
        else
          gain = string.format("volume=%.6f", base)
        end
        local graph = cue_slice_graph(
          kind, len, take.take.duration, take.looped ~= false, gain, fades
        )
        cue_slices[#cue_slices + 1] = {
          track = kind,
          start = cue.at,
          dur = len,
          fade_in = cue.fade_in,
          fade_out = cue.fade_out,
          hash = take.take.audio.hash,
          graph = graph,
          looped = take.looped ~= false,
          base_gain = base,
          tail_from = cue.tail_from,
          tail_gain = mix.tail_gain,
          pauses = pauses,
          pause_gain = mix.music.pause_gain,
          ramp_s = mix.music.ramp_s,
          loop_xfade_s = fades.loop_xfade_s,
          oneshot_out_s = fades.oneshot_out_s,
        }
        local slices = track_slices[kind]
        slices[#slices + 1] = {
          start = cue.at,
          dur = len,
          fade_in = cue.fade_in,
          fade_out = cue.fade_out,
        }
      end
    end

    return {
      plan = {
        chapter = chapter,
        total = total,
        sheet = { chapter = chapter, cues = sheet_cues },
        speech = speech_slices,
        cues = cue_slices,
        voice = place_plan(voice_slices, total),
        bed = place_plan(track_slices.bed, total),
        music = place_plan(track_slices.music, total),
        hit = place_plan(track_slices.hit, total),
        graph = mix_graph(title_end, mix.duck, mix.loudness, mix.peak_db),
        title_end = title_end,
        duck = {
          threshold = mix.duck.threshold,
          ratio = mix.duck.ratio,
          attack_ms = mix.duck.attack_ms,
          release_ms = mix.duck.release_ms,
          head_key = mix.duck.head_key,
        },
        loudness = mix.loudness,
        peak_db = mix.peak_db,
      },
    }
  end,
}
