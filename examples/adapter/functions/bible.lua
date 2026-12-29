-- Example adapter hook: define a special character without hardcoding in core.
return {
  point = "digest.bible",
  summary = "Keep game-system readouts mapped to a dedicated System character.",
  prompt = {
    {
      name = "system_character",
      order = 35,
      text = [[
SYSTEM CHARACTER RULES:
- A game-system status readout ("Name:", "HP:", "MP:", "Skill:", "Quest:") or notification is spoken by the special character "System".
- Include one character entity named "System" with hint field "voice" value "system".
- A "Name:" field in a readout names the character it describes, not the speaker.
]],
    },
  },
}
