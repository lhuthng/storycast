# Storycast

**A web novel in, a multi-voice audiobook out.**

Give Storycast a book — a website, or text files you already have — and it
produces one MP3 per chapter, with a different voice for every character, music
under the quiet parts and sound effects on the beats. It runs on one computer or
across a fleet of workers, and every step can be resumed.

Built for Vietnamese web novels, but nothing in the code is tied to one site or
one language.

> **Development status:** Storycast is in active development. The desktop app
> is **temporary** — its UI and layout are expected to change while workflows
> stabilize. CLI flags, APIs, and performance/memory usage are still evolving
> and not yet guaranteed.

---

## Using the App

The Storycast desktop app (`app/`) is the main way to work with a book:

- **Manage workspaces:** create or open a book workspace, edit settings, and
  configure LLM providers.
- **Browse & preview packs:** install and audition voices, sound effects,
  adapters, and engines from the registry.
- **Run locally or across machines:** start a local conductor with one click,
  or connect remote workers over SSH/join tokens (`Fleet`).
- **Track & fix chapters:** watch progress per chapter and step (`Pipeline`),
  inspect failures, retry or redo individual steps, and tweak cast voices
  (`Cast`).
- **Listen as you go:** preview lines, voice auditions, and mixed chapters in
  the built-in player.

### Run it (during development)

Prerequisites: Rust (`>= 1.88`), `ffmpeg`, `sox`.

```bash
git clone https://github.com/lhuthng/storycast.git && cd storycast

# 1. Build the backend binaries (bm + bm-tts)
make build

# 2. Launch the desktop app
cargo run --manifest-path app/Cargo.toml
```

Under the hood, the app talks to a per-workspace `bm conductor` daemon over
localhost HTTP/SSE and uses `bm-tts` for local ONNX speech synthesis. Shared
assets (models, voices, sound packs, scripts, and `llm.json`) live in your
Storycast Store (`~/.storycast/` by default, overridable with `STORYCAST_HOME`
or inside app settings).

---

## How a chapter flows

Four stages move each chapter through a workspace's ledger and content store:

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
    merge --> audio["ChapterAudio and CueSheet"]
```

1. **Crawl** — discovers, fetches, extracts, and cleans chapters.
2. **Digest** — translates (when needed), repairs, judges, builds the bible,
   attributes speakers, stages scenes, and places sound cues.
3. **Render** — casts voices, splits lines, synthesizes speech takes (via
   `bm-tts` or an engine driver), and prepares sound takes.
4. **Merge** — mixes speech takes, beds, hits, and music into the chapter output
   (configurable via `mix.output`) and cue sheet.

---

## Headless CLI & Workers (`bm`)

Everything the app does is also available through `bm` for scripts, servers, or
remote workers.

```bash
# Create a workspace from a JSON config file
bm --home ~/.storycast create mybook --config mybook.json

# Point at a TTS engine and LLM provider (providers live in <home>/.bm/llm.json)
bm --home ~/.storycast settings set mybook models.engine '"chatterbox"'
bm --home ~/.storycast settings set mybook models.llm '"openrouter"'

# Preview or run the pipeline directly
bm --home ~/.storycast run mybook --plan
bm --home ~/.storycast run mybook --until merge.mix
```

### Distributed runs (Conductor & Workers)

Run a persistent conductor for one workspace and connect workers from other
machines over TLS:

```bash
# Host the workspace conductor
bm --home ~/.storycast conductor --workspace /path/to/mybook --bind 127.0.0.1:9876

# Print a join token and join from another machine
bm --home ~/.storycast ctl --workspace /path/to/mybook join
bm --home ~/.storycast worker join <JOIN_TOKEN> --name laptop
```

You can also provision a remote worker over SSH with `bm worker provision`,
check local TTS assets with `bm worker setup`, or use `scripts/install-worker.{sh,ps1}`.

### Common commands

| Command | What it does |
| --- | --- |
| `bm create <name> --config <file>` / `bm ws ls` | Create or list workspaces |
| `bm status <name>` / `bm show <name> <ch> <contract>` | Inspect a workspace or chapter artifact |
| `bm settings get\|set <name> <path> [value]` | Read or change workspace settings |
| `bm run <name> [--until STEP] [--first N] [--last N] [--plan]` | Run or preview the pipeline |
| `bm stop` / `bm retry` / `bm recrawl` | Control runs, retry failed steps, or recrawl new chapters |
| `bm conductor --workspace <dir>` / `bm ctl` | Run or control a persistent workspace conductor |
| `bm worker join\|provision\|setup\|token` | Join, install, or check fleet workers |
| `bm cast` / `bm take` / `bm bible` | Inspect or edit cast voices, takes, and bible entities |
| `bm fn` / `bm library` / `bm chain` | Inspect script packages and hook chains |
| `bm pack` / `bm host` / `bm config` / `bm secret` / `bm version` | Manage R2 packs, host preflight, config, secrets, and build info |
| `make test` | `cargo test --workspace` + `clippy --all-targets -- -D warnings` (in `backend/`) |

---

## Layout

| Path | What lives there |
| --- | --- |
| `app/crates/storycast-app` | Temporary standalone GPUI desktop app (separate Cargo workspace) |
| `backend/crates/bm-kernel` | `bm`: pipeline, scripting, ledger, TLS fleet, HTTP conductor & `ctl` |
| `backend/crates/bm-protocol` | Shared DTOs for HTTP/SSE control plane, `.conductor.lock`, and `config.default.json` |
| `backend/crates/bm-tts` | `bm-tts`: local ONNX TTS sidecar (VieNeu, Pocket, Chatterbox, judge) |
| `backend/vendor/` | Vendored pure-Rust/ONNX crates (`chatterbox-rs`, `pocket-tts`, `sea-g2p`) |
| `library/scripts/` | Tracked script packages (`core`, `storya`); extra packages stay local |
| `origins/` | Untracked local engines, voice packs, sound packs, and adapters |
| `scripts/` | Worker bootstrap installers (`install-worker.sh`, `install-worker.ps1`) |
| `config.default.json` | Public defaults (`release_repo`, `registry_url`, default ports) |
| `workspaces/` | Per-book workspaces (settings, ledger, store, logs, output) |
| `docs/` | `ARCHITECTURE.md` and `APP_ARCHITECTURE.md` |
| `examples/` | Minimal annotated examples for engine hooks, adapters, and packs |

See [docs/APP_ARCHITECTURE.md](docs/APP_ARCHITECTURE.md) for the control plane
and desktop app notes, [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for the
backend architecture, and [examples/README.md](examples/README.md) for writing
extension hooks.
