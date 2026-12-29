local S = require "storya"

return {
  point = "crawl.discover",
  summary = "Crawl Storya table-of-contents pages to discover the book's chapter list.",
  http = true,
  program = function(ctx)
    local page = ctx.http.get(ctx.input.crawl.site)
    local source = page.url
    local title = html.select(page.text, S.book_title)[1].text
    local found, seen = {}, {}
    while page do
      local rows = html.select(page.text, S.rows)
      local numbers = html.select(page.text, S.number)
      local names = html.select(page.text, S.name)
      for at, row in ipairs(rows) do
        local url = url_join(source, row.attrs.href)
        if not seen[url] then
          seen[url] = true
          found[#found + 1] = { number = numbers[at].text, name = names[at].text, url = url }
        end
      end
      local next_page = html.select(page.text, S.next)[1]
      page = next_page and ctx.http.get(url_join(page.url, next_page.attrs.href)) or nil
    end
    table.sort(found, function(a, b)
      local x, y = tonumber(a.number) or 0, tonumber(b.number) or 0
      if x == y then return a.url < b.url end
      return x < y
    end)
    local tree = {}
    for at, row in ipairs(found) do
      tree[at] = { id = { node = "chapter", id = chapter_id(row.url) }, kind = "chapter",
                   ordinal = at, title = row.name, url = row.url }
    end
    return { title = title, source = source, tree = tree }
  end,
  gate = function(ctx, output)
    if #output.tree == 0 then
      return { action = "exit", code = "no_chapters", why = "the book's page lists no chapter" }
    end
    return { action = "next" }
  end,
}
