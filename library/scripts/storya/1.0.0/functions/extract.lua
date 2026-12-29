local S = require "storya"

return {
  point = "crawl.extract",
  summary = "Extract chapter title and prose paragraphs from a fetched Storya HTML page.",
  store = true,
  program = function(ctx)
    local page = ctx.input.pages[1]
    local source = ctx.store.get(page.body.hash)
    local number = html.select(source, S.chapter_number)[1].text
    local name = html.select(source, S.chapter_name)[1].text
    local lines = {}
    for _, p in ipairs(html.select(source, S.prose)) do
      for line in p.text:gmatch("[^\n]+") do
        lines[#lines + 1] = line
      end
    end
    return { chapter = ctx.step.id, url = page.url, title = number .. ": " .. name,
             text = table.concat(lines, "\n"), language = S.language }
  end,
  gate = function(ctx, output)
    if output.text == "" then
      return { action = "exit", code = "no_text", why = "no paragraph under " .. S.prose .. " in " .. output.url }
    end
    return { action = "next" }
  end,
}
