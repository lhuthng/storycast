# GPUI App & Distributed Control Architecture

Locked-in system shape for the standalone Storycast GPUI app, per-workspace
conductors, direct worker inspection, and the R2 pack registry. This document
records the agreed architectural boundaries before UI or API implementation.

## 1. Topology & Ownership

```mermaid
flowchart LR
    gh["GitHub Releases\n(bm, bm-tts, ONNX)"]
    r2["R2 Registry\n(voices, SFX, scripts, adapters, engines)"]

    app["GPUI App\n(standalone client)"]
    ind["Conductor\n(1 per workspace)"]
    wrk["Workers\n(local, LAN, or remote)"]

    app -->|"download / update"| gh
    app <-->|"public read / preview\ntoken-gated write"| r2
    app <-->|"HTTP/JSON + SSE\n(local v1; remote-ready)"| ind
    app <-->|"Direct HTTP/JSON + SSE\n(conductor-minted token)"| wrk
    ind <-->|"wire.rs TLS\n(leases + delta blobs)"| wrk
    ind -.->|"pull packs on miss"| r2
```

- **GPUI App (100% standalone client):** Not tied to any `<root>` or workspace.
  Opens any `.storycast` workspace descriptor, attaches to or spawns its
  Conductor, manages binaries, and browses/previews/edits R2 packs independently.
- **Workspace (self-describing, portable):** Lives in any folder on disk,
  identified by its `.storycast` descriptor. Holds only book-specific state:
  settings, configured workers, ledger, blobs, secrets, and workspace-local
  script overrides.
- **Conductor (1 per workspace, co-located with the workspace):** Spawned or
  attached locally by the App in v1; can sit permanently on a remote host in v2.
  Reads workspace settings to manage its workers, owns the ledger/scheduling,
  and continues running if the App closes.
- **Workers (anywhere — local, LAN, or remote):** Defined in workspace settings
  (not required to live on the same machine as the workspace). Execute jobs over
  `wire.rs` TLS and expose direct HTTP/JSON + SSE inspection/control.

## 2. Storage Layout & Config Layering

Shared heavy resources are separated from workspace folders so multiple
workspaces on the same machine never duplicate models, voices, SFX, or scripts.

### Global Defaults & Overrides

1. **`config.default.json` (tracked in repo):** Holds public defaults
   (`registry_url` for R2, `release_repo` for GitHub Releases, default ports) so
   forks and self-hosters immediately see where to customize them. Embedded into
   binaries at build time via `build.rs` as the fallback when running standalone.
2. **Shared Resource Root (`store_dir`):**
   - Defaults to `~/.storycast/` (user-selectable in App Global Settings, e.g.
     an external SSD; passed via `--home` / `BM_HOME`).
   - Holds deduplicated machine-level assets:
     - `config.json` — local overrides (`registry_url`, `release_repo`, etc.)
     - `llm.json` — shared LLM providers
     - `bin/` — downloaded `bm`, `bm-tts`, ONNX runtime
     - `origins/` — `engines/`, `voices/`, `packs/` (SFX), `adapters/`
     - `library/scripts/` — core and R2-downloaded script packages
   - `bm-kernel` separates `workspace_dir` from `store_dir`, keeping `--root` as
     a backward-compatible shorthand when both share one directory.
3. **Workspace Folder (anywhere on disk):**
   - `workspace.storycast` — descriptor (name, title, summary, local/remote
     conductor pointer)
   - `settings.json` — book config, referenced pack IDs, optional workspace
     `registry_url` override, configured workers
   - `scripts/` — optional workspace-local script overrides
   - `ledger.jsonl`, `store/`, `secrets` — pipeline state and workspace secrets
   - `.conductor.lock.json` (ephemeral, ignored) — `{ pid, port, auth_token, interface }`

### Secret Boundaries

- **App-local (OS Keychain):** R2 Maintainer Write Token, remote Conductor auth
  tokens.
- **Resource Root (`store_dir`):** Shared LLM API keys (`llm.json`), SSH
  provisioning settings.
- **Workspace folder (never in `.storycast`):** Site-specific crawler cookies
  and workspace secrets.

## 3. Protocols & Direct Worker Access

- **Conductor ↔ Worker:** Existing `wire.rs` binary TLS for job leasing and
  `NEED`/`WANT`/`BLOB` delta transfer.
- **App ↔ Conductor (`axum` HTTP/JSON + SSE):**
  - Authenticated with the local `auth_token` from `.conductor.lock.json` (blocks
    unauthorized local callers).
  - JSON endpoints for workspace CRUD, settings, plan/start/stop/retry/recrawl,
    cast/takes, worker roster, and token minting.
  - SSE stream for live state transitions, chapter × stage progress, worker
    join/leave, and conductor logs.
  - Media served via HTTP Range (`GET /media/...`) with a local file fast-path
    when same-machine, played via an embedded Rust audio backend (`rodio`/`cpal`).
- **App ↔ Worker Direct (`axum` HTTP/JSON + SSE):**
  - Keeps high-volume log streams, telemetry, and node controls off the Conductor.
  - App discovers workers from the Conductor (`GET /workers` + SSE), requests a
    short-lived scoped token (`read` or `admin`) from the Conductor, and connects
    directly to the worker using `Authorization: Bearer <token>`.
  - Worker verifies the token locally (signed with the shared pairing key) and
    scopes all log/job responses to the minting `conductor_id`.
  - **NAT fallback:** App tries direct worker URL first; if unreachable, falls
    back to relaying through the Conductor.
- **Control Parity (Conductor Full Authority + Direct App Path):**
  - **Conductor can do everything** (headless/CLI/API): every worker control
    (task priority chain, disable/enable tasks, capability re-check, alias,
    `max_jobs`, drain, auto-off policy) can be set from the Conductor.
  - **App exposes the same controls** via whichever path fits best (Conductor API
    for workspace config/policy, or directly on the Worker via its scoped token
    for live node actions). Whenever a live setting is changed directly on a
    Worker, the Worker notifies the Conductor over `wire.rs` (and Conductor emits
    an SSE update) so Conductor, Worker, and App always stay in sync.
- **Version Skew:** Every `/health` endpoint and worker handshake reports
  `{ version, git_sha, interface }` so the App can detect mismatches and offer
  one-click Conductor restart or worker self-update.

## 4. Multi-Conductor Workers, Discovery & Auto-Off

- **Multi-Conductor Support (zero duplicated storage):**
  - A worker can serve multiple Conductors concurrently up to its global
    `max_jobs` cap.
  - Blobs (`cache/` by SHA-256) and engine models (`origins/engines/`) are 100%
    shared; each job runs in an isolated temp dir.
  - Per-conductor state is minimal: connection/pairing entry plus `conductor_id`
    tags on active jobs and log buffers.
- **Stable Identity & Editable Alias:**
  - Each worker has an immutable `worker_id` (derived from its keypair/UUID)
    and a user-editable alias (`@mac`, `@thang`, etc.) synced from the App.
- **Task Priority Chain & Live Capability Re-check:**
  - Every worker carries an ordered priority list covering all pipeline tasks
    (`A > B > C`), where each task is either **active** (dispatched in priority
    order), **disabled by setting**, or **unavailable** due to a missing
    capability (e.g. missing `ffmpeg`/`sox` blocks `merge.mix`, missing model
    weights blocks `render.speak`).
  - A worker can **re-probe its capabilities on demand** (triggered from the
    App/Conductor) and push the updated capability set live over `wire.rs` + SSE
    so newly installed tools/models unlock blocked tasks without restarting.
- **Network Discovery & Dynamic Ports:**
  - **LAN:** Workers advertise `_storycast-worker._tcp.local.` via mDNS
    (non-sensitive metadata: alias, target, capabilities, version, port) for
    one-click pairing in the App.
  - **Remote / WAN:** Supported via Join Token or SSH provisioning.
  - **Wake/Attach:** A paired worker listens on one stable port; when a
    workspace Conductor starts on an ephemeral port, it sends a signed attach
    nudge so the worker joins over `wire.rs` TLS without port collisions across
    workspaces. (Pinned Conductor port remains optional for NAT'd workers.)
- **Configurable Worker Auto-Off (Health Timeout):**
  - Configurable from both Conductor policy and App/Worker settings.
  - Worker health-checks its attached Conductor(s). If **all** attached Conductors
    remain unreachable past a grace period (e.g. 5–10 min, long enough to
    survive restarts/updates), the worker executes its configured mode:
    - `exit` — cleanly shut down the worker process.
    - `standby` — unload `bm-tts`/ONNX models from RAM/VRAM and wait for a
      wake/attach nudge.
    - `never` — keep retrying indefinitely.

## 5. Pack Discovery & R2 Registry

Public R2 URLs are static HTTP (no public `ListObjects`), so discovery is
manifest-driven across three tiers:

1. **Root Catalog (`index.json`, fetched with `ETag`):** Lists all packs across
   `voices`, `packs` (SFX), `scripts`, `adapters`, and `engines` with
   `{ id, kind, name, version, language, tags, item_count, total_bytes, manifest_hash, updated_at }`.
2. **Per-Pack Manifest (`<kind>/<id>/manifest.json` + `manifest.lua`):** Full
   item list with name tags, language, and SHA-256 hashes. Cached locally by
   `manifest_hash`. (Optional compact per-kind catalogs enable instant
   cross-pack voice/SFX tag search across uninstalled packs.)
3. **Immutable Content-Addressed Blobs:** Cached indefinitely by SHA-256.
   Auditioning a remote voice or SFX downloads only that single clip to a temp
   preview cache—no full pack download required.

### Endpoint Scoping, Suggestions & Script Layers

- **Context-aware endpoint:**
  - Inside a workspace → uses the workspace's resolved `registry_url`.
  - Outside a workspace (standalone Pack Manager) → uses the App's switchable
    `registry_url` (defaulting to `config.default.json`).
- **Typed tag suggestions:** Creating/editing a workspace filters and suggests
  packs matching the slot's `kind`, `language`, and `tags`.
- **Unified merge status:** Local `store_dir` packs merged against R2 report
  `installed`, `update_available`, `remote_only`, `local_only`, or
  `local_modified`.
- **Script layers (`upstream pack` → `local cache` → `workspace override`):**
  App discovers scripts across all layers, supports plug-and-play attach/detach,
  forking an upstream script into workspace-local `scripts/` for editing,
  diffing against upstream, single-chapter dry-run testing, and resetting back
  to upstream.

### Maintainer Write Mode *(v2 — deferred past initial CLI-replacement release)*

Unlocked by entering a local-only R2 write token:
1. Drag-and-drop audio import (auto-computes SHA-256, duration, format) with
   staged local edits (`local_modified`) and explicit **"Review & Push"** instead
   of live uploads on every click.
2. Upload only missing blobs (`HEAD` by SHA-256 first—tag/metadata edits never
   re-upload audio).
3. Upload updated pack manifest.
4. Update `index.json` with HTTP `If-Match: <etag>` (re-fetch/merge/retry on
   conflict).
5. Includes a **Rebuild Index** action (using S3 `ListObjectsV2` via the write
   token) to recover if the bucket is edited outside the App.

## 6. UI Shape & Metadata Mapping

3-pane desktop layout (Antigravity-inspired dark obsidian surfaces, `1px`
hairline borders, compact top chrome, tabbed right drawer):

- **Design Principle — User-First, Visual Over Raw Text:**
  - Never clutter primary views with raw SHA-256 hashes or internal IDs (e.g.
    `7f06ddb0...:16`). Always surface human labels and visual indicators
    (`Ch 22 · Line 16 — Elena`, progress rings, waveforms, status dots,
    capability chips, flow edges). Keep raw hashes and IDs tucked behind
    tooltips, "Copy ID", or an expandable Technical Details section.

- **Left Sidebar (togglable):**
  - Top actions: `+ New Workspace` (form-driven), `Open .storycast`, `Packs`.
  - Workspace list grouped by state (`Running`, `Idle`).
  - Bottom pinned `Settings` (Resource Root, default R2 endpoint, LLM providers
    with **Test Connection**, dependency checks + install hints for `ffmpeg`/`sox`,
    binary updates, default external editor such as Zed/VS Code, disk usage &
    cache cleanup).
- **Center Canvas (Main Stage):**
  - **When a Workspace is selected** (header switcher: **Graph** | **Pipeline** | **Characters** | **Scripts**):
    - **Graph:** Interactive Conductor ↔ Workers node canvas. Empty state offers
      1-click **"Start Local"** (spawns local Conductor + attaches `@local`).
      Shows live job flow on edges, capability match badges (`model.lua`
      requirements vs. worker capabilities), active unit, load (`2/2`),
      per-worker throughput (`s/take`), and ghosted LAN-discovered devices ready
      to click-pair.
    - **Pipeline:** Overall progress + ETA bar, Run / **Graceful Pause** / Stop /
      Recrawl controls, top **`Failed (N)`** filter pill + **"Retry All Failed"**,
      and Chapter × Stage status matrix.
    - **Characters & Cast Studio:** Browse all characters from the Story Bible
      and cast roster; click a character to **list & play all of their dialogue
      segments** across chapters with synced text; **Live Voice Audition**
      (dispatch a single segment to a worker / dedicated audition worker with
      any candidate voice to preview without mutating workspace state, then
      1-click **"Replace Voice"** with stale-impact preview); and **Merge
      Characters** (Character A absorbs Character B's aliases and speaker
      segments, invalidating only affected segments for re-render).
    - **Scripts:** Hook chain (`Core` → `Adapter` → `Workspace`) driven by
      `manifest.lua` `functions[]`, plug-and-play attach/detach, fork upstream →
      local, and **"Open in Zed / VS Code"** (no built-in code editor; file
      watcher flags stale chapters without auto-running).
  - **When `Packs` is selected:**
    - Header source pill switches between **Live R2 endpoint** (standalone) and
      **Local / Workspace packs** (requires selecting a target workspace).
    - Metadata-driven cards: Sound packs (`sounds.lua`: `BED`/`HIT` pill,
      `duration`, `looped`, `level`, `#tags`, variation count); Voice packs
      (`manifest.lua`: `language`, `#tags`, clip playback); Engines (`model.lua`:
      `runtime.kind`, `runtime.languages`).
- **Right Panel (Extendable, Tabbed Inspector Drawer):**
  - Opens on selection with multi-tab support so you never lose context on the
    Graph or Pipeline:
    - **Conductor node** → Run/Pause/Stop/Plan, range & `--until`, stale notices
      (with Ignore), workspace settings (including audio quality & segment
      settings), and **Conductor Logs**.
    - **Worker node** → Alias rename, connect/disconnect/drain,
      **Task Priority Chain** (ordered list of all pipeline tasks, e.g.
      `render.speak > merge.mix > digest.* > crawl.*`, drag-to-reorder,
      per-task user toggle, and automatic **Unavailable** badges with exact
      missing-dependency reason such as *"Missing `ffmpeg`"* + live **"Re-check
      Capabilities"** button that re-probes the worker without restarting the
      fleet), `max_jobs`, auto-off policy, telemetry, binary update, and
      **Worker Logs** (All or filtered per-unit).
    - **Chapter / Failure** → Error trace, prompt/response inspector, **"Retry
      with alternate LLM model/provider"**, Copy Error/Prompt, single-line
      text/voice tweak + **"Re-render take & remix chapter"**.
    - **Pack / Sound / Voice** → Variation/clip playback and metadata/tag view.
- **Persistent Bottom Mini-Player Bar:**
  - Stays alive across tab/panel switches for playing voices, SFX, individual
    dialogue segments, audition previews, and full chapters (Play/Pause, scrub,
    `1x`/`1.25x`/`1.5x` speed, ±5s).

### Characters & Cast Studio — Performance & Invalidation Safety

Because a book can exceed 1,000 chapters (100,000+ dialogue segments), character
browsing, auditioning, voice replacement, and character merges must obey strict
performance and concurrency invariants:

- **Indexed, Paginated Segment Lookup (no full-book scans):**
  - The Conductor maintains an incremental character-to-segment index updated as
    `digest.attribution`, `render.lines`, `render.speak`, and `merge.mix`
    complete.
  - Endpoints serve cursor-paginated slices (`GET /characters/{id}/segments`),
    rendered in a GPUI virtualized list with lazy audio decode on play.
- **Active Cancellation of Obsolete In-Flight Jobs:**
  - When a voice is replaced or characters are merged, the Conductor immediately
    identifies every in-flight lease whose `input_key` is now obsolete, sends a
    `CANCEL <lease_id>` message over `wire.rs` so workers abort the running
    `bm-tts`/`ffmpeg` task immediately instead of waiting for completion, and
    rejects any late results from cancelled leases.
- **Atomic & Auditable Mutations:**
  - Cast changes and character merges (`CharacterMerged { from, into, aliases }`)
    are recorded as atomic ledger events rather than destructively editing raw
    historical artifacts—preventing half-applied state on crash, blocking
    self/cyclic merges, and keeping merges auditable/reversible.
  - Every mutation shows an exact dry-run impact preview (`N segments`,
    `M chapters`, `K in-flight jobs to cancel`) before confirming.
- **Isolated, Warm, Debounced Live Audition:**
  - Audition synthesis runs in an ephemeral scratch path (never writes to the
    workspace ledger or store).
  - Reuses a warm `bm-tts` worker process (or dedicated audition slot) to avoid
    cold-loading multi-GB models per click, and cancels any prior in-flight
    audition request if the user rapidly switches candidate voices.

## 7. Operational Expectations, Workspace Quality & Scope

- **Workspace Audio Quality & Segment Settings:**
  - Expose configurable `mix.output` (`format`, `bitrate`, `sample_rate`,
    `channels` — currently hardcoded to `48kHz mono mp3` in `mix/render.rs`)
    alongside `storage.take_tier`, `digest.part_chars`, and `mix.*` settings in
    Workspace Settings.
- **Long-Run Ergonomics:**
  - **Keep Awake** toggle (OS sleep prevention while running).
  - **Close-window guard:** closing the window during an active run offers
    *"Keep running in background (tray)"* vs *"Stop & Quit"*, with native OS
    notifications on completion or stall.
  - **Offline fallback:** gracefully use cached `index.json` + local packs when
    R2/GitHub is unreachable.
  - **Export / Reveal Output:** reveal rendered chapters in Finder and export
    clean audiobook folders (MP3 / M4B with chapter metadata).
  - **Impact Preview:** always show exact stale/invalidation counts before
    confirming cast changes, character merges, or deletes.
- **Stale Policy (Uniform Across Chapters, Packs, and Binaries):**
  - Always detect and report *what* is stale and *why*.
  - **Never** auto-update or auto-re-run without explicit user action.
  - Every stale notice can be explicitly **ignored/dismissed** (and un-ignored
    later).
- **Release Phasing:**
  - **v1 (CLI replacement & Studio):** Standalone GPUI app, local Conductor,
    multi-conductor workers, Graph + Pipeline + Characters/Cast Studio (segment
    playback, live voice audition, character merge) + Scripts (external editor),
    failure triage & retry, configurable audio quality/segment settings,
    read-only R2 packs & binary manager, mini-player, keep-awake/tray, export.
  - **v2 (Deferred):** Maintainer R2 Pack Authoring (drag-and-drop import,
    staged edits, push to R2) and Remote Conductor connection.

## 8. Unified Logging & Events

Replaces ad-hoc `eprintln!`, loose `boxes.jsonl`, and unrotated `*.log` files
with one structured event and log pipeline across Conductor and Workers:

- **Single Structured Record Format:**
  Every record carries `{ seq, ts, level, source, worker_id, worker_alias, conductor_id, chapter, step, unit, kind, message, meta }`.
  - CLI formats records as concise, human-readable lines.
  - App renders clickable chips (chapter, worker, step), level badges
    (`error` / `warn` / `info` / `debug`), search, pause-autoscroll, and
    collapsible `meta` (hiding raw hashes unless expanded).
- **Milestones vs. Verbose Split (Conductor Stays Lean):**
  - **Conductor** collects fleet milestones (`job.start`, `job.ok`, `job.fail`
    with captured error tail, `job.cancel`, `worker.join/leave`,
    `capabilities.updated`, `stale.detected`).
  - **Workers** keep verbose stdout/stderr (`bm-tts`, `ffmpeg`, debug traces)
    locally and stream them **directly** to the App over Worker HTTP+SSE
    (scoped to `conductor_id`) only when inspected.
- **Ring Buffer + Rotating NDJSON + Pinned Failure Tails:**
  - In-memory ring buffer + broadcast channel (Conductor & Workers) powers live
    SSE streaming (`GET /logs/stream?level=&chapter=&step=&unit=&after_seq=`)
    with lossless reconnect via `after_seq`.
  - Size-capped rotating NDJSON on disk: `<workspace>/logs/conductor.jsonl` and
    `<worker>/logs/worker.jsonl`.
  - Failed attempts pin their captured stderr/LLM diagnostic tail into the
    workspace store so failure details remain inspectable even after log
    rotation.

## 9. Naming Glossary

### Binaries & Crates

| Name | Path | Role |
| :--- | :--- | :--- |
| **`bm`** | `backend/crates/bm-kernel` | Core CLI, Conductor daemon (`bm conductor`), and Worker (`bm worker`). |
| **`bm-protocol`** | `backend/crates/bm-protocol` | Pure-Rust DTO crate (HTTP/JSON + SSE types, `.storycast` schema, `config.default.json`) shared by `backend/` and `app/`. |
| **`Storycast`** (`storycast-app`) | `app/` | Standalone GPUI desktop app (`Storycast.app` on macOS), kept in a separate Cargo workspace so GPU deps never affect headless `bm` builds. |

### Files & Folders

| Name | Location | Role |
| :--- | :--- | :--- |
| **`config.default.json`** | Repo root (embedded at build) | Public defaults (`registry_url`, `release_repo`). |
| **Store** (`STORYCAST_HOME`) | `~/.storycast/` (user-selectable) | Shared Resource Root: `config.json`, `llm.json`, `bin/`, `origins/`, `library/`, `cache/`. |
| **`<name>.storycast`** | Inside any workspace folder | Double-clickable workspace descriptor opened by the App. |
| **`.conductor.lock`** | Inside workspace (ephemeral) | `{ pid, port, auth_token, interface }` of the running Conductor. |
| **`logs/conductor.jsonl`** | Inside workspace | Rotating structured Conductor logs. |
| **`logs/worker.jsonl`** | Inside worker dir | Rotating structured Worker logs. |

### Domain Concepts & UI Labels

- **Conductor** (`bm conductor`), **Worker** (`bm worker`, immutable `worker_id` + editable **alias**), **Worker Grant** (short-lived scoped bearer token for direct App → Worker access).
- **Registry** (R2 catalog serving **Voice Packs**, **Sound Packs**, **Script Packs**, **Adapters**, **Engines**).
- **Priority Chain** (per-worker ordered task list: `Active` / `Disabled` / `Unavailable`), **Audition** (ephemeral single-segment preview), **Character Merge** (`CharacterMerged { from, into }`).
- **UI Navigation:** Left Sidebar (`+ New Workspace`, `Open`, `Packs`, workspace list, `Settings`) · Center Views (**`Fleet`** | **`Pipeline`** | **`Cast`** | **`Scripts`**) · Right Tabbed **`Inspector`** · Bottom **`Player`**.

## 10. Implementation Milestones

Each milestone ships independently with `make test` (`cargo test --workspace` +
`cargo clippy --all-targets -- -D warnings`) green before moving to the next:

- **M0 — Foundations (`bm-kernel`, `bm-protocol`):**
  - `config.default.json` (embedded fallback + local `Store` override).
  - Decouple `workspace_dir` from `store_dir` (`--home` / `STORYCAST_HOME`, keeping `--root` backward-compatible).
  - `<name>.storycast` workspace descriptor read/write.
  - Configurable `mix.output` (`format`, `bitrate`, `sample_rate`, `channels`) in workspace settings (replacing hardcoded `48kHz mono mp3` in `mix/render.rs`).
- **M1 — Structured Logging & Worker Engine (`bm-kernel`):**
  - Unified structured log record, in-memory ring buffer, rotating NDJSON (`logs/conductor.jsonl`, `logs/worker.jsonl`), pinned failure diagnostic tails.
  - Active `CANCEL <lease_id>` over `wire.rs` to abort obsolete in-flight jobs immediately.
  - Per-worker ordered **Priority Chain** + live **Re-check Capabilities**.
  - Multi-conductor worker support (`conductor_id`-scoped state/logs, stable `worker_id` + editable alias) and configurable Auto-Off (`exit` / `standby` / `never`).
- **M2 — Control Plane (`bm-kernel`, `bm-protocol`):**
  - Persistent `bm conductor` daemon (`.conductor.lock` + local auth token + graceful pause/resume + signed wake/attach + LAN mDNS discovery).
  - `axum` HTTP/JSON + SSE on Conductor (workspaces, runs, chapters/units, failures/retry, logs stream, Range media streaming, worker roster, Worker Grant minting).
  - `axum` HTTP/JSON + SSE on Worker (verified by Worker Grant, scoped to `conductor_id`, NAT fallback via Conductor, full Control Parity).
- **M3 — Cast Studio Backend & R2 Registry Client (`bm-kernel`):**
  - Incremental `character → segments` index + cursor-paginated API.
  - Ephemeral warm **Audition** endpoint + atomic **Voice Replace** and **Character Merge** (with dry-run impact preview + `CANCEL` of obsolete leases).
  - Read-only R2 **Registry** client (`index.json` + ETag cache, per-pack manifest cache, single-clip preview fetch, install/update/remove, offline fallback, and initial `index.json` generator helper) + binary downloader wiring.
- **M4 — GPUI App Shell, Fleet & Pipeline MVP (`app/`):**
  - Standalone GPUI app (Antigravity 3-pane obsidian UI, `Cmd+K`, persistent bottom `Player` via `rodio`/`cpal`, Keep Awake, tray/close guard, OS notifications).
  - Form-driven workspace create/open, **`Fleet`** node canvas (1-click Start Local, live flow, LAN ghost nodes), **`Pipeline`** matrix + failure triage/retry, **`Inspector`** tabs (Conductor, Worker priority chain + capability re-check + direct logs), **`Scripts`** hook chain + Open in Zed/VS Code.
- **M5 — GPUI Cast Studio, Packs & Polish (`app/`):**
  - **`Cast`** studio UI (virtualized character segment browser, playback, live Audition, Replace Voice with impact preview, Character Merge).
  - **`Packs`** browser (Live R2 vs Workspace/Local, metadata-driven cards for Voices/SFX/Engines/Adapters, instant preview).
  - Export (MP3/M4B) / Reveal in Finder, Storage breakdown & cache cleanup.
- **v2 (Post-v1):** Maintainer R2 Pack Authoring (drag-and-drop import, staged edits, push with `If-Match`) and Remote Conductor connection.
