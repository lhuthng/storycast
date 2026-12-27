# Storycast

**A web novel in, a multi-voice audiobook out.**

Give Storycast a book — a website, or text files you already have — and it
produces one MP3 per chapter, with a different voice for every character, music
under the quiet parts and sound effects on the beats. It runs on one laptop or
on a cluster of rented machines, and every step can be resumed.

Built for Vietnamese web novels, but nothing in the code is tied to one site or
one language.

---

## Run it

Prerequisites: Rust, ffmpeg, sox. Python 3 is used only by maintainer scripts under `tools/`; the app itself is pure Rust.

`bm` is the single entry point. Build it and make a workspace from a JSON
config file:

```bash
git clone lhuthng/storycast.git && cd storycast
make bm
cat > mybook.json <<'JSON'
{
  "book": { "title": "My Book" },
  "language": { "source": "vi", "target": "vi-VN" }
}
JSON
./backend/target/debug/bm --root . create mybook --config mybook.json
```

The config file is a JSON object merged over the default workspace settings.
The first ledger event is the `create` itself. Settings hold names and choices
only.

Point the workspace at its models. Engines and packs live outside the
repository, under `origins/` (or `--origins <dir>`; the default is
`<root>/origins`). An engine is a tiny manifest plus a driver:

```lua
-- origins/engines/my-engine/model.lua
return {
  name = "my-engine",
  runtime = { command = { "python3", "runtime/driver.py" }, secrets = { "ENGINE_KEY" } },
}
```

LLM providers live in `<root>/.bm/llm.json` under `providers`, each with
`kind`, `base_url`, `api_key` and `model`. The workspace setting `models.llm`
selects one provider by name. That file is the only LLM provider setting.

The driver speaks one JSON-lines protocol on stdin/stdout (`describe`,
`voices`, `prepare`, `status`, `speak`). Voice packs are model-neutral and go
under `origins/voices/<name>/`; sound packs go under `origins/packs/<name>/`.
Adapters go under `origins/adapters/<name>/`. The `vi-VN` and `en-US`
adapters hold language vocabulary; optional `system-vi-VN` and `system-en-US`
adapters hold reusable prompts for the `Hệ thống` and `System` special
characters. `language.adapter` can list more than one adapter and loads only
the ones a workspace names. There are no hardcoded TTS backends in the
repository.

Local origins, adapters and extra script packages stay out of git. Published
bundles live on R2: `tools/setup-origins.py` builds the local `origins/` tree
from local engine trees and archives, and `tools/publish-origins.sh` uploads
them.

```bash
./backend/target/debug/bm --root . settings set mybook models.engine '"my-engine"'
./backend/target/debug/bm --root . settings set mybook models.llm '"openrouter"'
```

Run the pipeline, or look first:

```bash
./backend/target/debug/bm --root . run mybook --plan
./backend/target/debug/bm --root . run mybook --until merge.mix
```

Useful `bm` commands (all take `--root .` from the checkout):

| Command | What it does |
| --- | --- |
| `bm create <name> --config <file>` / `bm ws ls` | Make a workspace from a JSON config file, or list workspaces |
| `bm status <name>` | Show a workspace |
| `bm settings get\|set <name> <path> [value]` | Read or change a setting |
| `bm run <name> [--until STEP] [--first N] [--last N]` | Run the pipeline |
| `bm run <name> --plan` | Show what would run |
| `bm show <name> <chapter> <contract>` | Show an artifact of a chapter |
| `bm fn ls <name>` / `bm fn chain <name> <point>` | Show the scripts a workspace can reach |
| `bm worker --at <host:port> --secret-file <file>` | Join a conductor; add `--runtime` for model or driver work |
| `make test` | `cargo test --workspace` + `clippy --all-targets -- -D warnings` |

## How a chapter flows

Four stages move one chapter through a ledger and content store per workspace:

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

1. **Crawl** — a crawler script package discovers, fetches and cleans chapters.
2. **Digest** — model steps prepare, attribute, stage, place sounds, and build
   the chapter script and bible.
3. **Render** — `render.cast`, `render.lines` and `render.speak` turn the script
   into takes through the engine driver; `render.sound` prepares sound takes.
4. **Merge** — takes, beds, hits and music are mixed into the chapter MP3 and
   cue sheet.

Scripts live in `library/scripts/` as packages. `core` and `storya` are
tracked; other packages stay local and are published to R2. Each workspace
also has its own `functions/`. Engine and adapter origins attach their
`functions/` before workspace scripts. A special character is not hardcoded:
a workspace or adapter prompt defines it as a Bible entity with a `voice` hint,
and cast picks a voice from the hint tags.

## Retired pipeline

The old pipeline crates (`bm-core`, `bm-proto`, `bm-inductor`, `bm-agent`), the
`bm-tts` sidecar and its vendored runtimes, the `preset-manager` admin UI, the
old pack/sound/release tools and their parity scripts, and the old config files
(`aws.default.json`, `aws-policy.json`, `llm.default.json`,
`voices.default.json`, `profiles/presets.json`) are removed.

The old dashboard, scheduler, cloud and provisioning commands were not ported.
`docs/cloud.md` and the older pack and adapter notes describe removed paths
and stay only as reference.

## Layout

| Path | What lives there |
| --- | --- |
| `backend/crates/bm-kernel` | `bm`: contracts, scripts, engine driver client, pipeline |
| `library/scripts/` | Core script packages (`core`, `storya`); other packages stay local and are published to R2 |
| `origins/` | Local origins (not tracked, published to R2): engines, voice packs, sound packs, adapters |
| `tools/` | Setup and publish helpers for origins, plus workspace configs |
| `workspaces/` | One directory per book: settings, ledger, store, audio |
| `docs/` | `ARCHITECTURE.md` and notes on old paths |

`docs/ARCHITECTURE.md` is the map of how the pieces fit.
