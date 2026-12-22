-- The digest.assemble step: joins the staged parts into one script and
-- numbers the anonymous speakers across the chapter in first-appearance order.

local function copy_line(line)
  return {
    id = line.id,
    sources = line.sources or {},
    speaker = line.speaker,
    text = line.text,
    mood = line.mood or {},
    tokens = line.tokens or {},
  }
end

return {
  point = "digest.assemble",
  summary = "Merge a chapter's staged parts into its script.",
  tags = { "digest", "text" },
  program = function(ctx, input, extra)
    local chapter = ctx.step.id
    local prepared = input.PreparedPart
    local staged = input.StagedPart
    if type(prepared) ~= "table" then
      error("not a list of PreparedPart")
    end
    if type(staged) ~= "table" then
      error("not a list of StagedPart")
    end
    if #prepared ~= #staged then
      error("the staged parts do not match the chapter's parts")
    end
    for i = 1, #prepared do
      if prepared[i].id ~= staged[i].part then
        error("the staged parts do not match the chapter's parts")
      end
    end

    local profiles = {}
    for _, profile in ipairs((extra and extra.profiles) or {}) do
      profiles[profile.part .. ":" .. tostring(profile.n)] = profile.profile
    end
    local numbers = {}
    local next_n = 1
    local lines = {}
    local dropped = {}
    local anonymous = {}
    for _, part in ipairs(staged) do
      for _, line in ipairs(part.lines or {}) do
        local out = copy_line(line)
        local speaker = out.speaker
        if speaker and speaker.kind == "unnumbered" then
          local key = part.part .. ":" .. tostring(speaker.n)
          local assigned = numbers[key]
          if not assigned then
            assigned = next_n
            next_n = next_n + 1
            numbers[key] = assigned
            local profile = profiles[key]
            if profile then
              anonymous[#anonymous + 1] = { n = assigned, profile = profile }
            end
          end
          out.speaker = { kind = "anonymous", chapter = chapter, n = assigned }
        end
        lines[#lines + 1] = out
      end
      for _, item in ipairs(part.dropped or {}) do
        dropped[#dropped + 1] = item
      end
    end

    local cues = {}
    local sound = input.SoundCues
    if sound ~= nil then
      if type(sound) ~= "table" or type(sound.cues) ~= "table" then
        error("not a SoundCues")
      end
      if sound.chapter ~= chapter then
        error("SoundCues names chapter " .. tostring(sound.chapter) .. ", not " .. chapter)
      end
      cues = sound.cues
    end

    local warnings = {}
    for _, warning in ipairs((extra and extra.warnings) or {}) do
      warnings[#warnings + 1] = { code = warning.code, text = warning.text }
    end

    return {
      chapter = chapter,
      lines = lines,
      cues = cues,
      dropped = dropped,
      warnings = warnings,
      anonymous = anonymous,
    }
  end,
}
