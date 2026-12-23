# Architecture

How Storycast turns chapters into audio, and where each piece lives.

`bm` (crate `bm-kernel`) is the single entry point of the pipeline. It owns no
TTS backends: engines, voice packs, sound packs and adapters live
in a local origins folder, outside git, and are published to R2. Core script
packages (`core`, `storya`) are tracked; extra packages such as `relibrary`
stay local and are published to R2. `tools/setup-origins.py` builds the local
origins tree and `tools/publish-origins.sh` uploads it. The old
`bm-core` / `bm-proto` / `bm-inductor` / `bm-agent` crates and the `bm-tts`
sidecar are removed.

## Kernel pipeline

A workspace holds one book under `<root>/workspaces/<name>/`: `settings.json`,
`ledger.jsonl`, a content-addressed `store/`, and its own `functions/`.
`bm create <name> --config <file>` makes one: it merges the file's JSON object
over the default settings and writes the first ledger event, `create`.

One chapter moves through steps in four stages (`crawl`, `digest`, `render`,
`merge`). The kernel plans jobs from the ledger and store, and runs them in
place or leases them to workers:

```mermaid
flowchart LR
    site["Book site or text"] --> crawl["crawl"]
    crawl --> source["SourceText"]
    source --> digest["digest"]
    digest --> script["Script, Bible and Cast"]
    script --> render["render: cast, lines, speak, sound"]
    origins["origins: engines, voices, packs, adapters"] -.-> render
    render --> takes["Takes and sound takes"]
    takes --> merge["merge.mix"]
    merge --> audio["ChapterAudio (MP3) and CueSheet"]
```

- **Crawl**: `crawl.discover`, `crawl.fetch`, `crawl.extract`, `crawl.clean`.
  Crawler script packages live in `library/scripts/`.
- **Digest**: model steps (`digest.translate`, `digest.repair`,
  `digest.judge`, `digest.bible`, `digest.attribution`, `digest.staging`,
  `digest.sound`) and op steps (`digest.prepare`, `digest.assemble`).
- **Render**: `render.cast`, `render.lines`, `render.speak` (driver call to the
  TTS engine), `render.sound`.
- **Merge**: `merge.mix` mixes speech takes, beds, hits and music into the
  chapter MP3 and cue sheet. A shared or workspace script at
  `merge.mix.effect` can return an FFmpeg filter for each line.

## Scripts and origins

- **Scripts**: `bm` loads core, crawler, recipe packages, engine and adapter
  functions, and workspace functions into a chain per point. Script packages
  live under `<library>/scripts/<package>/<version>/`. Engine and adapter
  `functions/*.lua` attach before workspace scripts.
- **Origins**: the default folder is `<root>/origins`; pass `--origins <dir>`
  to change it. Settings hold names and choices only:
  - `settings.models.engine` names an engine package at
    `<origins>/engines/<name>/model.lua`.
  - `settings.models.llm` names an LLM provider in `<root>/.bm/llm.json`.
    Each entry holds `kind`, `base_url`, `api_key` and `model`; the setting
    selects the entry by name. The file is the only LLM provider setting.
  - `settings.language.adapter` (or `language.target`) names one adapter or
    a list of adapters at `<origins>/adapters/<name>/manifest.lua`. The
    `vi-VN` and `en-US` adapters hold language vocabulary and normalization.
    The optional `system-vi-VN` and `system-en-US` adapters hold the reusable
    `Hệ thống` and `System` special-character prompts; a workspace adds one
    only when its story needs it. A genre adapter such as
    `fantasy-isekai-en-US` can be listed after `en-US`.
  - `settings.casting.voice_packs` names voice packs at
    `<origins>/voices/<name>/manifest.lua`.
  - `settings.sound.packs` names sound packs at
    `<origins>/packs/<name>/manifest.lua`.
- **Workers**: `bm worker` joins an inductor. Every worker runs op and script
  steps; model and driver steps are offered only to workers whose `--runtime`
  matches (`model` / `llm` / `openai-chat`, or `driver` / `driver:<name>`).
  Job packets carry library packages, workspace files, settings and origin
  files.

## Speech

An engine is a tiny `model.lua` naming its driver
(`runtime = { command = {...}, secrets = {...} }`) plus the driver and optional
weights in the same folder. An engine may also carry `functions/*.lua` hooks.
Chatterbox maps a line's mood to `controls.expression`; VieNeu rewrites
written laughs, sighs and throat-clears as tags in the request text. The
driver speaks one JSON-lines protocol on stdin/stdout: `describe`, `voices`,
`prepare`, `status` and `speak`. The kernel knows no model names and has no
per-model switches; `controls` and `seed` pass through from the take.

A voice pack is model-neutral: a language, tags, and clips or a prompt for
voices the driver does not own. The cast registry merges the driver's own
voices with the pack voices the driver's `describe` accepts. Packed voices are
prepared once before their first `speak`.

Tags are `female`, `male`, `narrator` and `system`, plus age and mood tags.
Core reserves only the Narrator role. A special character (a system voice, an
oracle, an in-story announcer) is a normal Bible entity. The optional
`system-vi-VN` and `system-en-US` prompt adapters define `Hệ thống` and
`System` as such entities with `voice = "system"`; a workspace or adapter
prompt can define other special characters the same way. The Bible creates the entity,
attribution names its entity id, and cast picks a voice from the hint tags.
The kernel and core scripts have no reserved special-character speaker.
`voices_per_profile` is a ceiling; with no fitting voice, anonymous speakers
fall back to the Narrator voice.


## Sound

Sound packs live under `<origins>/packs/<name>/`, named by
`settings.sound.packs`. A pack's manifest names its `assets/` folder, which
holds `sounds.lua` and the clips under `files/` by hash. Entries match by tags;
a cue picks a clip by tags and variety, and the take records level, hold and
loop behaviour for the mix.

## Retired and pending

- `bm-core`, `bm-proto`, `bm-inductor`, `bm-agent` and `bm-tts` are removed,
  along with the vendored engine runtimes and their parity tools.
- Pending: anonymous profiles move from adapters into workspace settings;
  text normalization moves into core by language; engine and provider secrets
  live in the secrets store.
- Legacy `crawlers/` site scripts, `docs/cloud.md` and older pack/adapter notes
  describe removed paths and stay only as reference.
