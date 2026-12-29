return {
  point = "crawl.fetch",
  summary = "Fetch a Storya chapter URL over HTTP and gate on HTTP 200.",
  http = true,
  program = function(ctx)
    local page = ctx.http.get(ctx.input.chapter.url)
    return { pages = { { url = page.url, status = page.status, headers = page.headers, body = page.body } } }
  end,
  gate = function(ctx, output)
    local page = output.pages[1]
    if page.status ~= 200 then
      return { action = "exit", code = "http_" .. page.status, why = "HTTP " .. page.status .. " from " .. page.url }
    end
    return { action = "next" }
  end,
}
