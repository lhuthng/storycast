# Extending Storycast (`examples/`)

Minimal, annotated examples of the extension points that normally live under
`origins/` (outside git) or inside a workspace's `functions/` folder. Copy any
folder into your Storycast Store (`~/.storycast/origins/` or `--origins <dir>`)
and adapt it.

## Layout

| Example | Where it goes | What it shows |
| --- | --- | --- |
| [`engine/`](engine/) | `origins/engines/<name>/` | `model.lua` manifest + a `render.speak.pre` Lua hook (`sanitize.lua`) |
| [`adapter/`](adapter/) | `origins/adapters/<name>/` | `manifest.lua` + prompt-injection hooks (`digest.bible`, `digest.staging`) |
| [`pack/`](pack/) | `origins/packs/<name>/` | Minimal sound pack `manifest.lua` skeleton (no audio blobs) |

## Hook chain order

At each hook point (e.g. `digest.bible`, `digest.staging`, `render.speak.pre`),
`bm` builds a chain in this order:

1. **Core** (`library/scripts/core/...`)
2. **Recipe / crawler packages** (`library/scripts/<pkg>/...`)
3. **Engine & adapter hooks** (`origins/engines/<name>/functions/*.lua`, `origins/adapters/<name>/functions/*.lua`)
4. **Workspace overrides** (`<workspace>/functions/*.lua`)

Inspect the live chain for any workspace with:

```bash
bm --home ~/.storycast fn ls <workspace>
bm --home ~/.storycast chain <workspace> digest.bible
bm --home ~/.storycast chain <workspace> render.speak.pre
```

## Engine vs. adapter rule of thumb

- Put **TTS-specific quirks** in the **engine** (`origins/engines/<name>/functions/`):
  punctuation cleanup (`render.speak.pre`), mood-to-tag mapping, duration gates,
  or sound-effect retagging.
- Put **language, genre, and character prompt rules** in the **adapter**
  (`origins/adapters/<name>/functions/`): defining a special character like
  `System` or `Hệ thống` in `digest.bible`, attribution rules, staging format,
  or genre sound cues.

## Common hook shapes

- **Prompt injection** (`prompt = { { name, order, text } }`): merges a named
  section into the step's LLM prompt sorted by `order` (see
  [`adapter/functions/bible.lua`](adapter/functions/bible.lua)).
- **Pre/post transform** (`pre = function(ctx, input) return input end`):
  deterministically transforms a step's input or output in Lua (see
  [`engine/functions/sanitize.lua`](engine/functions/sanitize.lua)).
- **Metadata fields:** `summary` and `tags` are displayed by `bm fn ls` and the
  desktop app's script inspector.
