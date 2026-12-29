-- The translation step: the source text into the target language, part by part.
local function rules(ctx)
  local language = ctx.settings.language or {}
  local target = language.target or ""
  return {
    {
      name = "language",
      order = 10,
      text = [[
Translate the text into ]] .. target .. [[.
Keep every paragraph break of the text as it is.
Answer with one JSON value: {"text": "..."} and nothing else.
]],
    },
  }
end

return {
  point = "digest.translate",
  summary = "Translate a chapter part from the source language into the workspace target language.",
  prompt = rules,
  post = function(ctx, raw)
    return { text = raw.text }
  end,
  gate = function(ctx, output)
    if type(output.text) ~= "string" or output.text == "" then
      return {
        action = "retry",
        code = "no_text",
        feedback = "The text is empty. Translate the part and keep its paragraph breaks.",
        why = "the translation has no text",
      }
    end
    return { action = "next" }
  end,
}
