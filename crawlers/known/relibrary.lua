-- crawlers/known/relibrary.lua — Re:Library, a WordPress site whose index
-- groups chapters under Prologue, volumes and Extra.
--
-- The site's own chapter numbers restart in every volume, and some links do
-- not agree with their slugs. `discover` therefore ignores those numbers and
-- assigns one dense number in index order. The group title travels with each
-- chapter as `section`.

local L = {
  groups = "div.su-spoiler",
  group_title = ".su-spoiler-title",
  links = "ul.rl-subpages a",
  body = "div.entry-content > p, div.entry-content > blockquote p",
  headline = "h1.entry-title",
  headline_fallback = "article h1, main h1",
}

local SKIP = {
  ["leave a comment"] = true,
  ["share this:"] = true,
  ["support us"] = true,
  ["footnotes:"] = true,
}

local function trim(s)
  return (string.gsub(s, "^%s*(.-)%s*$", "%1"))
end

local function chrome(line)
  local low = string.lower(line)
  return SKIP[low] or low:sub(1, 6) == "views:" or low:sub(1, 12) == "share this:"
end

function discover(input)
  local entry = input.params.entry
  if not entry or entry == "" then
    error("params.entry is not set — point it at the book's index page")
  end
  local r = fetch(entry)
  if r.status ~= 200 then
    return { blocked = { class = "unknown", detail = "index page: HTTP " .. tostring(r.status) } }
  end
  local why = challenge(r)
  if why then
    return { blocked = { class = "challenge", detail = "index page: " .. why } }
  end

  local out, seen = {}, {}
  for _, group in ipairs(select_all(r.body, L.groups)) do
    local section = trim(select(group.html, L.group_title))
    local links = select_all(group.html, L.links)
    if section ~= "" and #links == 0 then
      log("section " .. section .. " has no chapter links")
    end
    for _, link in ipairs(links) do
      local href = link.attrs.href or ""
      if href ~= "" and href:sub(1, 1) ~= "#" then
        local url = abs_url(r.url, href)
        if not seen[url] then
          seen[url] = true
          out[#out + 1] = {
            n = #out + 1,
            url = url,
            title = trim(link.text),
            section = section,
          }
        end
      end
    end
  end
  if #out == 0 then
    error("no chapters under " .. L.groups .. " — the index markup changed")
  end
  log("index: " .. #out .. " chapters in reading order")
  return { chapters = out, total = #out }
end

function crawl(input)
  if not input.url then
    error("no URL for ch" .. tostring(input.n) .. " — discover() must map it")
  end
  local r = fetch(input.url)
  if r.status == 404 or r.status == 410 then
    return { none = true, reason = "HTTP " .. tostring(r.status) }
  end
  local why = challenge(r)
  if why then
    return { blocked = { class = "challenge", detail = why } }
  end
  if r.status ~= 200 then
    return { blocked = { class = "unknown", detail = "HTTP " .. tostring(r.status) } }
  end

  local headline = trim(select(r.body, L.headline))
  if headline == "" then
    headline = trim(select(r.body, L.headline_fallback))
  end
  local paragraphs = {}
  for _, p in ipairs(select_all(r.body, L.body)) do
    local text = sanitize(strip_tags(p.html))
    for raw in string.gmatch(text .. "\n", "(.-)\n") do
      local line = trim(raw)
      if line ~= "" and not chrome(line) then
        paragraphs[#paragraphs + 1] = line
      end
    end
  end
  if #paragraphs == 0 then
    return { blocked = { class = "empty", detail = "no prose in " .. L.body } }
  end

  local body = table.concat(paragraphs, "\n\n")
  if headline ~= "" and body:sub(1, #headline) ~= headline then
    body = headline .. "\n\n" .. body
  end
  return { text = body, url = r.url }
end
