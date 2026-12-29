-- Example adapter hook: keep system notifications on their own spoken lines.
return {
  point = "digest.staging",
  summary = "Stage system notifications as separate lines from narration or dialogue.",
  prompt = {
    {
      name = "system_character",
      order = 35,
      text = [[
SYSTEM CHARACTER RULES:
- A game-system status readout or notification is its own System line even when adjacent to narration.
- Start a new line at each speaker change; never merge a system readout with narration or dialogue.
]],
    },
  },
}
