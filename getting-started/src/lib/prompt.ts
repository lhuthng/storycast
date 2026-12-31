import type { Catalog } from '../data/catalog';

export interface SetupInput {
  sourceKind: 'url' | 'epub' | 'txt' | 'md';
  sourceUrl: string;
  bookStructure: 'auto' | 'chapters' | 'volumes' | 'single';
  sourceLanguage: string;
  targetLanguage: string;
  needsTranslation: boolean;
  computeTags: string[];
  runtimePref: 'any' | 'onnx' | 'python';
  priority: 'balanced' | 'quality' | 'fast';
  notes: string;
}

export function buildSetupPrompt(input: SetupInput, catalog: Catalog): string {
  const targetEngines = catalog.engines.filter(
    (e) => e.languages.includes(input.targetLanguage) || e.languages.includes('multi'),
  );
  const targetAdapters = catalog.adapters.filter(
    (a) => a.language === input.targetLanguage || a.language === 'multi',
  );

  const engineLines =
    targetEngines.length > 0
      ? targetEngines
          .map((e) => {
            const parts = [
              `- \`${e.id}\` (${e.languages.join(', ')}) [${e.tags.join(', ')}] — ${e.summary}`,
            ];
            if (e.covers.length) parts.push(`  - covers: ${e.covers.join('; ')}`);
            if (e.limits) parts.push(`  - limits: ${e.limits}`);
            return parts.join('\n');
          })
          .join('\n')
      : `- (None listed for \`${input.targetLanguage}\` — report an engine gap.)`;

  const adapterLines =
    targetAdapters.length > 0
      ? targetAdapters
          .map((a) => {
            const parts = [`- \`${a.id}\` — ${a.summary}`];
            if (a.covers.length) parts.push(`  - covers: ${a.covers.join('; ')}`);
            if (a.limits) parts.push(`  - limits: ${a.limits}`);
            return parts.join('\n');
          })
          .join('\n')
      : `- (None listed for \`${input.targetLanguage}\` — report an adapter gap.)`;

  const scriptLines = catalog.scripts
    .map((s) => {
      const parts = [`- \`${s.id}\` — ${s.summary} **Args:** ${s.args.join(', ')}`];
      if (s.covers.length) parts.push(`  - covers: ${s.covers.join('; ')}`);
      if (s.limits) parts.push(`  - limits: ${s.limits}`);
      return parts.join('\n');
    })
    .join('\n');

  const sourceLine =
    input.sourceKind === 'url'
      ? `- Source URL: ${input.sourceUrl.trim() || '<paste your book URL here>'}`
      : `- Local file format: \`${input.sourceKind}\` (built-in via \`bm import <ws> <path>\`)${input.sourceUrl.trim() ? ` — ${input.sourceUrl.trim()}` : ''}`;

  const structureLabel: Record<SetupInput['bookStructure'], string> = {
    auto: 'auto / infer from book or URL',
    chapters: 'flat chapter list',
    volumes: 'volumes -> chapters',
    single: 'short volume / 1 file = 1 chapter',
  };

  const computeText = input.computeTags.length > 0 ? input.computeTags.join(', ') : 'cpu';

  const notesBlock = input.notes.trim()
    ? `\n- Extra notes / sample:\n  ${input.notes.trim().replace(/\n/g, '\n  ')}`
    : '';

  return `You are a Storycast setup helper.

## 1. Role & Hard Boundaries
- The user runs the Storycast app only and NEVER modifies \`core\` or Rust source code.
- Ignore voice packs completely (voices are chosen later in the app).
- Reuse existing packages first. Only reference package IDs listed verbatim in Section 3.
- If you cannot fetch the URL or inspect the book, do NOT guess CSS selectors — set \`confidence: "low"\` and explain what could not be checked.
- Keep Lua text-cleanup regexes conservative (never break opening quotes/apostrophes like \`'Never'\` or \`don't\`).

## 2. User Input
${sourceLine}
- Book structure: \`${structureLabel[input.bookStructure]}\`
- Source language: \`${input.sourceLanguage}\`
- Target language: \`${input.targetLanguage}\`
- Needs translation: \`${input.needsTranslation ? 'yes' : 'no'}\`
- Hardware / compute available: \`${computeText}\`
- Runtime preference: \`${input.runtimePref}\` · Priority: \`${input.priority}\`${notesBlock}

## 3. Available Packages (for \`${input.targetLanguage}\`)

### Engines (TTS)
${engineLines}

### Adapters (language & genre rules)
${adapterLines}

### Existing Scripts / Crawlers (with required arguments)
- \`local\` (built-in \`bm import\`) — Imports local \`.epub\`, \`.txt\`, \`.md\`, or chapter/volume folders directly into the workspace (no crawler script needed). Supports \`--granularity auto|file|headings\` and \`--volume "<name>"\`.
${scriptLines}

### Sound Effect Packs
${catalog.soundPacks.map((p) => `\`${p}\``).join(', ')}

## 4. Book Structure & Lua Hook Contract
Storycast's \`Book.tree\` natively supports nested \`volume\` / \`section\` -> \`chapter\` trees (plus \`prologue\` / \`interlude\` / \`extra\`).
- For **local files**, recommend the exact \`bm import <ws> <path>\` flags (\`--granularity auto|file|headings\`, \`--volume\`).
- For **web novels**, any drafted \`crawl.discover\` returns \`{ title, source, tree }\` with nested \`volume\`/\`section\` nodes when the site groups by volumes/arcs, or a flat \`chapter\` list otherwise.

Workspace overrides live under \`functions/*.lua\`. Three shapes exist:

1. **Prompt injection** (\`digest.translate\`, \`digest.repair\`, \`digest.judge\`, \`digest.bible\`, \`digest.attribution\`, \`digest.staging\`, \`digest.sound\`):
\`\`\`lua
return {
  point = "digest.bible",
  summary = "Short one-line description.",
  prompt = {
    { name = "unique_rule_name", order = 45, text = [[...rules for the LLM...]] },
  },
}
\`\`\`

2. **Pre/post transform** (e.g. \`render.speak.pre\`):
\`\`\`lua
return {
  point = "render.speak.pre",
  summary = "Short one-line description.",
  tags = { "render", "tts" },
  pre = function(_ctx, input)
    return input
  end,
}
\`\`\`

3. **Crawler program + gate** (\`crawl.discover\`, \`crawl.fetch\`, \`crawl.extract\`):
\`\`\`lua
return {
  point = "crawl.fetch",
  summary = "Fetch a chapter page and gate on HTTP 200.",
  http = true, -- or store = true for crawl.extract
  program = function(ctx)
    -- Host helpers: ctx.http.get(url), ctx.store.get(hash), html.select(html_str, css), url_join(base, href), chapter_id(url)
    -- crawl.discover reads ctx.input.crawl.site
  end,
  gate = function(ctx, output)
    return { action = "next" } -- or { action = "exit", code = "...", why = "..." }
  end,
}
\`\`\`

## 5. Scoping Rules for Lua Files
- \`crawler\`: reusable for the whole site (no single-book hardcoding). Set \`package_hint\`.
- \`adapter\`: reusable for the genre/language (no book-specific character names). Set \`package_hint\`.
- \`engine\`: reusable TTS text cleanup or quirk fix.
- \`workspace\`: specific to this book only.

## 6. How to Reply (User First, Structured Block Second)
1. **Start with a short, plain-English guide for the user** (no jargon):
   - **Can I run this book right now?** (*Yes / Partially / Not yet* — plus any blocker like login/paywall/anti-bot.)
   - **What to pick in Storycast:** recommended engine, language/style packs, crawler (if supported), and sound packs — 1 short line explaining why.
   - **What's missing:** suggested sound packs or site support to add, and any quick workaround.
   - **Extra Lua files (if any):** 1 short sentence per file explaining what it fixes for this book.
2. **Then end with one JSON block** (so the user can save it or send it back for review):

\`\`\`json
{
  "picks": {
    "engine": "engine id or null",
    "adapters": ["adapter ids"],
    "crawler": { "package": "script id or null", "args": { "crawl.site": "url" } },
    "sound_packs": ["sound pack names"]
  },
  "gaps": [
    { "level": "pack | script | kernel", "kind": "sound_pack | crawler | adapter | engine | format", "suggested_names": ["optional-pack-name"], "why": "plain reason" }
  ],
  "draft_files": [
    { "scope": "crawler | adapter | engine | workspace", "package_hint": "optional-slug", "path": "functions/example.lua", "content": "-- valid Lua" }
  ],
  "review_evidence": {
    "observed": ["DOM selectors, chapter URL pattern, or formatting quirks actually seen"],
    "unverified": ["Anything blocked or assumed"]
  },
  "confidence": "high | medium | low"
}
\`\`\`

## 7. Pre-Flight Self-Check
1. Plain-English guide comes **first**, before the JSON block.
2. Every ID in \`picks\` exists verbatim in Section 3 (and no voice packs are included).
3. If \`source_url\` matches an existing crawler, reuse it and fill its \`args\`.
4. Any Lua file is valid, scoped correctly, and does not break opening quotes/apostrophes.
5. Every sound-pack gap suggests concrete pack names.`;
}
