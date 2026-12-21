-- The judge step: accept a part unless it rewrites the meaning of the source.
return {
  point = "digest.judge",
  prompt = {
    {
      name = "how",
      order = 10,
      text = [[
Judge the text of this part. Accept it unless it rewrites the meaning.
Answer with one JSON value: {"accepted": true, "findings": [{"start", "end", "code", "why"}]}.
]],
    },
  },
  post = function(ctx, raw)
    return { accepted = raw.accepted, findings = raw.findings }
  end,
  gate = function(ctx, output)
    if not output.accepted then
      return {
        action = "jump",
        to = "digest.repair",
        scope = "chapter",
        code = "rejected_part",
        feedback = "The judge rejected the part. Keep the meaning of the source.",
        why = "the judge rejected the part",
      }
    end
    return { action = "next" }
  end,
}
