# Engine expression from mood

How canonical script mood reaches an engine without putting engine syntax in
the script or prompt.

## Problem

- Every speech segment already has a canonical `mood` from the staging prompt
  (`mood_palette()` in `bm-core/src/assemble/mood.rs`). Sound-only segments have
  no mood and `Planned::plan()` removes them.
- `plan_render()` turns that mood into `(temperature, silence_p)` for
  sampling, plus engine expression directives for engines that support tags.
- Engines differ:
  - Chatterbox Turbo takes bracket tags prepended to text (`[angry]`,
    `[surprised]`, `[happy]`, `[sarcastic]`, `[dramatic]`, `[narration]`, ...).
  - VieNeu has no mood-tag input. It uses sampling parameters and inline
    non-verbal emotion tokens only.
  - Pocket's temperature is capped to `0.0` by the inductor planner
    (`plan_units`); the legacy agent render path does not apply that cap.
  - Gemini is tagless.
- A future engine may take inline tags, an SSML style, or a style prompt.

The gluing point must be an engine capability, not an `if engine == ...` in
the planner, and not bracket tags written into the script.

## Layers

| Layer | Owns | Data |
| --- | --- | --- |
| Script / prompt | Acting intent | canonical `mood` string only |
| Delivery planner (`bm-core`) | Mood resolution and sampling | `Delivery { mood, take_mood, temperature, silence_p }` |
| Engine behavior (`bm-core::voices`) | Engine capability and mapping | `expression(mood) -> &'static [&'static str]` |
| Render plan / wire | Cache identity and transport | `expression: Vec<String>` |
| Sidecar (`bm-tts`) | Engine syntax and placement | Chatterbox prefixes tags per chunk; VieNeu ignores empty directives |

`expression` holds **engine directives**: opaque strings chosen by the
engine's behavior. For Chatterbox they are bracket tags. For a future engine
they can be style names or markup tokens. The planner never reads their syntax.

## Delivery planning

The canonical mood table and helper live in `bm-core/src/assemble/mood.rs`:

```rust
/// Canonical acting mood, parsed once from the script's free-form mood string.
/// Covers the 18 palette moods plus observed synonyms (`panicked`, etc.).
pub enum Mood { Neutral, Calm, Reflective, Grand, Sarcastic, Amused, /* ... */ Other(String) }

/// Sampling projection: same values as the old mood_cluster()/take_for_mood().
impl Mood { pub fn take_mood(&self) -> &str; pub fn take_params(&self) -> (f64, f64); }

pub struct Delivery { /* private fields: mood, take_mood, temperature, silence_p */ }
impl Delivery {
    pub fn for_mood(raw: &str) -> Delivery;
    pub fn for_segments(segments: &[Value], idx: &[usize]) -> Delivery;
}
```

`Delivery` keeps both forms. Take parameters use the existing sampling
projection so current audio and cache keys stay stable. Expression mapping
uses `Delivery.mood`, which preserves distinctions the sampling cluster
collapses (`sarcastic` vs `amused`, `grand` vs `excited`, `reflective` vs
`calm`). Unknown moods become `Other` and get no expression directive.

In `EngineBehavior`:

```rust
/// Whole-utterance expression directives for a canonical mood.
/// Empty means this engine uses sampling parameters only.
fn expression(&self, _mood: &Mood) -> &'static [&'static str] {
    &[]
}
```

- `VieneuBehavior`, `PocketBehavior`, `GeminiBehavior`: default empty.
- `ChatterboxBehavior`: returns the table below.
- A new engine adds its declaration, its behavior impl (mapping), and its
  sidecar handling. The planner, script, prompt, and take naming do not change.

Planner flow:

```text
segment.mood
  -> Delivery::for_mood()
  -> behavior.expression(&delivery.mood)
  -> RenderUnit.expression
```

`plan_render()` takes the engine name and derives both `speaks_runs()` and
`expression()` from its behavior, so callers no longer pass a separate `local`
flag.

## Chatterbox rules

Chatterbox's tags condition the whole utterance when prepended to the text.
Apply directives **per chunk** in `bm-tts/src/chatterbox.rs`, after
`clean_text()` and `split_chunks()`:

```text
prefix = validated tags joined by " "
for chunk in chunks:
    input = if prefix.is_empty() { chunk } else { prefix + " " + chunk }
    generate_with_voice(input, conditioning, options)
```

Chunks are separate model calls. A tag added before splitting would only
condition the first chunk.

Boundary checks:

- Accept only tags from a closed Chatterbox whitelist. Never copy a raw script
  mood string into `[...]`.
- Keep `[tag]` out of `RenderUnit.text`, the script, and the cue text. Script
  text stays the words the narrator reads.
- Keep expression tags separate from nonverbals. Nonverbals are inline tags
  that already replace a written sound in `text`; expression is whole-utterance
  delivery carried beside `text`.
- Keep the tag list in one owner. The mapping lives in `bm-core`; a `bm-tts`
  contract test parses every directive from every behavior against
  `chatterbox_rs::ParalinguisticTag`.
- Chatterbox still uses the mood `temperature` from the existing table. Tune
  temperature only after earproofing; `silence_p` is still ignored by the
  Chatterbox sidecar.

Chatterbox mapping:

| Canonical mood | Directive | Status |
| --- | --- | --- |
| `angry` | `[angry]` | tested |
| `panicked`, `fear` | `[fear]` | untested |
| `surprised`, `shocked` | `[surprised]` | `surprised` tested |
| `sarcastic`, `ironic`, `smug` | `[sarcastic]` | `sarcastic` tested |
| `excited`, `happy` | `[happy]` | `excited` tested |
| `grand` | `[dramatic]` | approved; the tag is not spoken aloud |
| `reflective` | `[narration]` | approved for all reflective lines, including character lines |
| `whispering` | `[whispering]` | only if a script uses this mood |
| `neutral`, `calm`, `amused`, `sad`, `cold`, `stern`, `urgent`, `gossipy`, unknown | none | sampling parameters carry the mood; `[crying]` is too strong for ordinary `sad` |

Audition files: `workspaces/vampire-princess-rose-colored-dream/auditions/mood-expression-ab/README.md`. The `prod-temp/` pairs were approved; the root pairs use greedy decoding to isolate the tag.

## Plan, wire, and cache

`expression: Vec<String>` with `#[serde(default)]` is carried by:

- `RenderUnit` (`bm-core/src/assemble/plan.rs`)
- `Take` (`bm-core/src/assemble/renderplan.rs`)
- `RenderUnitSpec` (`bm-proto/src/lib.rs`)
- `InferBody` in `bm-tts/src/server.rs`

Both render paths carry it:

- `bm-inductor/src/state/plan.rs::take_spec()` copies `Take.expression` into
  `RenderUnitSpec`.
- `bm-agent/src/stages.rs::render_offered_units()` calls `tts.infer(...)` with
  the unit's expression.
- The legacy path `bm-agent/src/stages.rs::run_render()` plans locally with
  `plan_render()` and also calls `tts.infer(...)` with the unit's expression.
- `bm-agent/src/tts.rs::infer()` sends `expression` on `/infer`.
- `Inner::render()` passes it to the selected backend. VieNeu and Pocket ignore
  it; Chatterbox validates and applies it.

`take_key()` appends the expression strings only when the list is non-empty:

- VieNeu keys stay identical -> no re-render.
- Untagged Chatterbox takes keep their keys.
- Tagged Chatterbox takes get new content-addressed files.
- Changing a mapping tag changes only that mood's takes.
- Old plans/takes/inductors still parse (`serde(default)`).
- No script redigest is needed; `mood` is already on every speech segment.

Tag placement or whitelist changes do not change the directive list. Bump
`CHATTERBOX_SAMPLER_REVISION` (or add a separate Chatterbox expression
revision) when those application rules change.

The sidecar `/policy` advertises `expression: true`. Before sending a
non-empty expression list, `bm-agent/src/tts.rs` checks that flag and refuses
to render on a sidecar that lacks it. This prevents an old sidecar from
rendering untagged audio under a tagged take key. Update sidecars and workers
together.

## Future run-based engines

`Planned::runs()` currently returns one run per segment. If an engine later
folds segments into runs and both sets `speaks_runs() == true` and returns a
non-empty expression, it must group runs by `(speaker, expression)`: two moods
in one breath cannot share one tag. The run's sampling parameters still use
the existing hottest-mood rule across its segments; split the run when the
expression differs. Chatterbox plans one unit per segment
(`speaks_runs() == false`), so this does not affect it.

## Checks

- Unit: `Mood` / `Delivery::for_mood` preserves `sarcastic`/`amused`,
  `grand`/`excited`, `reflective`/`calm`; unknown mood maps to no directive.
- Unit: every engine behavior returns a known tag subset; VieNeu/Pocket/Gemini
  return empty; legacy `take_key` for VieNeu stays unchanged; non-empty
  expression changes the key.
- Unit: `plan_render()` propagates expression; old `Take` JSON without the
  field loads.
- Sidecar: every chunk of a long line gets the tag; an unknown tag returns
  HTTP 400 before synthesis; `/policy` advertises `expression: true`; every
  behavior directive parses as a `ParalinguisticTag`.
- Compatibility: an old `/policy` without `expression: true` makes
  `Tts::infer()` refuse non-empty expression without posting `/infer`.
- Earproof: `workspaces/vampire-princess-rose-colored-dream/auditions/mood-expression-ab/`.
