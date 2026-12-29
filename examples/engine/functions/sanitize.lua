-- Example engine hook: deterministic text cleanup before TTS synthesis.
-- Place at origins/engines/<name>/functions/sanitize.lua.
local REPLACEMENTS = {
  [0x2018] = "'",
  [0x2019] = "'",
  [0x201C] = '"',
  [0x201D] = '"',
  [0x2013] = ", ",
  [0x2014] = ", ",
  [0x2026] = "...",
}

local function sanitize(text)
  local out = {}
  for _, cp in utf8.codes(text) do
    local rep = REPLACEMENTS[cp]
    if rep ~= nil then
      out[#out + 1] = rep
    elseif cp < 0x200B or cp > 0x200D then
      -- drop zero-width characters
      out[#out + 1] = utf8.char(cp)
    end
  end
  local s = table.concat(out)
  s = s:gsub("[ \t]+", " ")
  s = s:gsub("^%s+", ""):gsub("%s+$", "")
  return s
end

return {
  point = "render.speak.pre",
  summary = "Normalize smart punctuation and strip zero-width chars before TTS.",
  tags = { "render", "tts", "example" },
  pre = function(_ctx, input)
    if type(input) == "table" and type(input.text) == "string" then
      input.text = sanitize(input.text)
    end
    return input
  end,
}
