# Storycast Setup Prompt Specification

This document defines the structured prompt used by the **Getting Started**
page (`getting-started/`) so users can feed a book URL or sample to any chat AI
and get back:

1. Concrete **picks** from existing Storycast packages (engine, adapters,
   crawler + arguments, sound packs — never voice packs).
2. Explicit **gaps** (missing sound packs with suggested names, missing
   crawlers/adapters/formats) tagged by `level` (`pack` | `script` | `kernel`).
3. Optional **draft Lua files** (`crawler` / `adapter` / `workspace` scope) and
   **review evidence** ready to hand to a maintainer or coding agent.

## User Inputs Collected Before Copying

| Field | Purpose |
| --- | --- |
| `source_url` / `local_format` | Book URL (for web crawlers) or local format (`epub`, `txt`, `md`) |
| `source_language` | Language of the source text (e.g. `en`, `vi`, `ja`, `zh`) |
| `target_language` | Audiobook output language (e.g. `en-US`, `vi-VN`) — filters engines & adapters |
| `needs_translation` | Whether `digest.translate` is required (auto-set when source ≠ target) |
| `hardware` | Compute & runtime preference (`cpu`, `mlx`, `cuda`, `cloud`; `onnx` / `python` / `any`; quality vs speed) |
| `notes` / `sample_excerpt` | Optional tone/genre hints or pasted chapter snippet |

## Prompt Structure (7 Sections)

1. **Role & Hard Boundaries** — Users use the app only and never edit `core` or
   Rust source. Ignore voice packs. Only pick IDs present in the catalog. Never
   guess CSS selectors if the URL cannot be fetched.
2. **User's Pre-Filled Input** — Source, languages, translation flag, hardware
   preferences, and optional notes/sample.
3. **Available Packages (Filtered by `target_language`)** — sourced from each
   package's `manifest.lua` / `model.lua` via `bm_protocol::CatalogEntry` in R2
   `index.json`:
   - **Engines:** ID + language + `runtime.tags` (`onnx`, `cpu`, `mlx`, `cuda`,
     `python`, `fast`, `expressive`) + `summary` + `covers` + `limits`.
   - **Adapters:** ID + `summary` + `covers` (concrete things the adapter
     handles).
   - **Scripts / Crawlers:** ID + `summary` + `covers` + `args` (e.g.
     `crawl.site`) + `limits`, plus built-in local `bm import`.
   - **Sound Packs:** Names only (`common`, `arcane`, `dark-fantasy`, etc.).
   - *(Voice packs are intentionally excluded.)*
4. **Lua Hook Contract (Only for Genuine Script Gaps)** — The 3 real Lua hook
   shapes:
   - Prompt injection (`digest.*`): `{ point, summary, prompt = { { name, order, text } } }`
   - Transform (`render.speak.pre`): `{ point, summary, tags, pre = function(ctx, input) ... end }`
   - Crawler (`crawl.discover`, `crawl.fetch`, `crawl.extract`): `{ point, summary, http | store, program = function(ctx) ... end, gate = function(ctx, output) ... end }` with real host helpers (`ctx.http.get`, `ctx.store.get`, `html.select`, `url_join`, `chapter_id`).
5. **Scoping Rules** — Tag each draft file as `crawler`, `adapter`, `engine`, or
   `workspace` (no book-specific character names in `crawler` or `adapter`).
6. **Output Order (User First, JSON Second)** — Start with a short,
   plain-English guide for the user (whether the book works right now, what to
   pick, what's missing, and what any generated Lua file fixes), followed by
   one structured JSON block (`picks`, `gaps`, `draft_files`,
   `review_evidence`, `confidence`) to keep or hand back for review.
7. **Pre-Flight Self-Check** — Verify the plain-English guide comes first,
   all picked IDs exist in Section 3, Lua uses only real hook shapes (without
   breaking quotes/apostrophes), and unverified assumptions are listed under
   `review_evidence.unverified`.
