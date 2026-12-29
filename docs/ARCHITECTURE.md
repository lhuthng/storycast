# Architecture

How Storycast turns chapters into audio, and where each piece lives.

> **Note:** Storycast is in active development. Interfaces, CLI flags, and
> performance characteristics may change. The GPUI desktop client (`app/`) is
> temporary.

## Crates & Binaries

The repository has two Cargo workspaces so desktop GPU dependencies never affect
headless backend builds:

- **`backend/`**
  - `bm-kernel` (`bm`) — CLI, pipeline scheduler, Lua/JS script host, ledger,
    content-addressed store, TLS fleet wire protocol, HTTP/SSE `conductor`
    daemon, and `ctl` client.
  - `bm-protocol` — shared pure-Rust DTOs for the control plane,
    `.conductor.lock`, settings schemas (including `mix.output`), and embedded
    defaults from `config.default.json`.
  - `bm-tts` (`bm-tts`) — local ONNX TTS sidecar (VieNeu, Pocket, Chatterbox,
    and optional declared-sound judge) with no Python dependency.
  - `vendor/` — vendored engine crates (`chatterbox-rs`, `pocket-tts`,
    `sea-g2p`).
- **`app/`**
  - `storycast-app` — temporary standalone GPUI desktop client talking to a
    Conductor over HTTP/JSON + SSE.

## Storage Layout

Shared heavy resources are separated from per-book workspaces:

- **Store (`--home` / `STORYCAST_HOME`, default `~/.storycast/`):**
  `config.json`, `llm.json`, `bin/`, `origins/`, `library/`, and `cache/`.
- **Workspace (`<dir>`):** `settings.json`, `ledger.jsonl`, content-addressed
  `store/`, optional workspace `functions/`, logs, and ephemeral
  `.conductor.lock` while a conductor daemon is running.
- `--root` remains a shorthand when store and workspaces live under one folder.

## Kernel Pipeline

One chapter moves through four stages (`crawl`, `digest`, `render`, `merge`).
`bm` plans jobs from the ledger and store, and runs them locally or leases them
to workers:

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

- **Crawl**: `crawl.discover`, `crawl.fetch`, `crawl.extract`, `crawl.clean`.
- **Digest**: model steps (`digest.translate`, `digest.repair`, `digest.judge`,
  `digest.bible`, `digest.attribution`, `digest.staging`, `digest.sound`) and
  op steps (`digest.prepare`, `digest.assemble`). Supports per-step redo and a
  manual prompt/paste flow for debugging or external LLMs.
- **Render**: `render.cast`, `render.lines`, `render.speak`, `render.sound`.
- **Merge**: `merge.mix` combines speech takes, beds, hits, and music into the
  chapter audio (configured via `mix.output`) and cue sheet. A `merge.mix.effect`
  hook can return per-line FFmpeg filters.

## Scripts and Origins

- **Scripts**: `bm` chains core scripts, recipe packages, engine and adapter
  `functions/*.lua`, and workspace overrides at each hook point. `core` and
  `storya` are tracked under `library/scripts/`; extra packages stay local and
  can be distributed via the R2 registry.
- **Origins** (`<home|root>/origins`, overridable with `--origins`):
  - `engines/<name>/model.lua` — TTS engine manifest + driver or weights.
  - `voices/<name>/manifest.lua` — model-neutral voice packs.
  - `packs/<name>/manifest.lua` — sound packs (`sounds.lua` + hashed clips).
  - `adapters/<name>/manifest.lua` — language vocabulary, normalization, and
    optional genre/character prompt adapters.
- **LLM providers**: `<home|root>/.bm/llm.json` holds provider entries (`kind`,
  `base_url`, `api_key`, `model`). Workspaces select them by name via
  `settings.models.llm` (and optional per-stage overrides).

## Speech (`bm-tts` & Engine Protocol)

Engines speak a JSON-lines protocol on stdin/stdout (`describe`, `voices`,
`prepare`, `status`, `speak`). Local ONNX engines are served by `bm-tts`, which
runs an HTTP server on localhost and supports VieNeu, Pocket, and Chatterbox.

- `bm-kernel` pools `bm-tts` sidecar processes per `(engine, models_dir, voices_file)`
  with idle TTL eviction and `BM_TTS_EXIT_ON_STDIN_EOF=1` so sidecars exit if
  their parent worker dies.
- ONNX sessions bound intra-op threads (`(cores / 2).clamp(1, 8)` by default),
  disable spinning, and enable memory arena shrinkage to control RAM usage.
- Chatterbox lazy-loads and drops its `speech_encoder` after extracting voice
  prompts; voices reload automatically when `voices.json` changes.
- Cast tags (`female`, `male`, `narrator`, `system`, age/mood) map Bible
  entities to voices without hardcoding special-character speakers in core.

## Control Plane & Fleet

- **`bm conductor --workspace <dir>`** runs a persistent `axum` HTTP/JSON + SSE
  daemon for one workspace, writing `{ pid, port, auth_token, interface }` to
  `.conductor.lock`.
- **`bm ctl`** talks to a running Conductor over `.conductor.lock` for headless
  control (status, run/pause/stop, retry, workers, join tokens).
- **`bm worker join <token>`** connects over TLS (`wire.rs`) for job leasing
  and delta blob transfer (`NEED`/`WANT`/`BLOB`). Workers can be installed over
  SSH via `bm worker provision` or `scripts/install-worker.{sh,ps1}`.
- **Releases & self-updates:** `.github/workflows/release.yml` publishes `bm`
  and `bm-tts` binaries for `darwin-arm64`, `linux-x86_64`, `linux-arm64`, and
  `windows-x86_64`. Defaults live in `config.default.json`.
