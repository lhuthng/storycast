-- Minimal prompt adapter manifest. Place at origins/adapters/<name>/manifest.lua.
-- Enable it in a workspace via `settings.language.adapter` (string or list).
return {
  name = "example-system-en-US",
  language = "en-US",
  summary = "Example LitRPG/system voice adapter.",
  covers = {
    "Name/HP/MP/Skill/Quest status readouts",
    "dedicated System voice entity hint",
  },
  functions = {
    "functions/bible.lua",
    "functions/staging.lua",
  },
}
