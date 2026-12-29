-- Minimal prompt adapter manifest. Place at origins/adapters/<name>/manifest.lua.
-- Enable it in a workspace via `settings.language.adapter` (string or list).
return {
  name = "example-system-en-US",
  functions = {
    "functions/bible.lua",
    "functions/staging.lua",
  },
}
