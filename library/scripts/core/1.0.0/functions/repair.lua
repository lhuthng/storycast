-- The repair step: proofread a part and report every edit it made.
return {
  point = "digest.repair",
  summary = "Clean up punctuation, OCR artifacts, and formatting glitches before staging.",
  prompt = {
    {
      name = "how",
      order = 10,
      text = [[
Proofread the text for natural spoken audiobook narration. Keep its wording and its paragraph breaks.
Fix typos and make exaggerated, translated, or decorative text speakable by a TTS engine:
- Simplify stacked punctuation to one natural mark: any mix containing "?" (such as "!!?", "??!", "?!", "…?") becomes "?"; repeated "!" (such as "!!") becomes "!"; repeated dots or "…" ("..", "…") become "," mid-sentence or "." at the end.
- Remove decorative, UI, or scene-break symbols (◆, ◇, ▼, ·, ~, horizontal bars) and replace inline symbols ("→", "×") with natural words or commas.
- Rewrite non-English, anime-style, or stretched interjections and vocalizations into natural spoken English equivalents a voice actor would say (for example, "-Uwaah-" or "Uwaah" -> "Whoa!", "Aahyaa" -> "Ah!", "Theeen" -> "Then", "Kyah" -> "Eek!").
- Smooth awkward hyphenated stutters that TTS trips on into natural spoken words (for example, "Hu-huh" -> "Huh", "Th-there" -> "There", "No-no" -> "No, no").
- Normalize fullwidth punctuation (for example, "：" -> ":").
- Remove a stray leading comma at the start of a sentence or paragraph (", Her highness..." -> "Her highness...").
- Remove a stray comma before a period or exclamation mark (", ." -> ".", ", !" -> "!").
- Strip footnote superscript digits (¹²³⁰⁴⁵⁶⁷⁸⁹).
- Close any clearly unbalanced quotation marks, and keep curly quotation marks unchanged so dialogue boundaries remain intact. Keep paragraph breaks unchanged.
Answer with one JSON value: {"text": "...", "edits": [{"start", "end", "before", "after"}]}.
The offsets are byte offsets into the text sent.
]],
    },
  },
  post = function(ctx, raw)
    return { text = raw.text, edits = raw.edits }
  end,
  gate = function(ctx, output)
    local input = ctx.input.text or ""
    local text = output.text or ""
    if text:match("^%s*{%s*\"text\"%s*:") then
      return {
        action = "retry",
        code = "wrapped_json",
        feedback = "Put only the plain proofread chapter text inside \"text\", not another JSON object.",
        why = "the repaired text is wrapped in a JSON object",
      }
    end
    if #text < #input * 0.8 or #text > #input * 1.25 then
      return {
        action = "retry",
        code = "length",
        feedback = "Keep the text's length within 0.8 to 1.25 of the input's.",
        why = "the repaired text is outside 0.8 to 1.25 of the input's length",
      }
    end
    if output.edits ~= nil and type(output.edits) ~= "table" then
      return {
        action = "retry",
        code = "bad_edits",
        feedback = "Answer with edits as a list of {start, end, before, after}.",
        why = "the edits are not a list",
      }
    end
    for _, edit in ipairs(output.edits or {}) do
      local whole = type(edit) == "table" and type(edit.start) == "number"
        and type(edit["end"]) == "number" and type(edit.before) == "string"
      if not whole
        or edit.start < 0 or edit.start ~= math.floor(edit.start)
        or edit["end"] < edit.start or edit["end"] ~= math.floor(edit["end"])
        or input:sub(edit.start + 1, edit["end"]) ~= edit.before
      then
        return {
          action = "retry",
          code = "bad_edits",
          feedback = "Each edit's start and end are byte offsets into the input, and its before is the input text at those byte offsets.",
          why = "an edit's before is not the text at its offsets",
        }
      end
    end
    return { action = "next" }
  end,
}
