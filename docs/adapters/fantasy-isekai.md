# Fantasy isekai prompts

> **Removed pipeline:** the prompt material below describes the old adapter
> flow. Adapters now live at `origins/adapters/<name>/manifest.lua` locally
> and are published to R2. The `bm-inductor` commands, `adapters/` checkout
> paths and the `profiles/presets.json` preset switch were removed with the
> old pipeline.

The `fantasy-isekai` preset uses `fantasy-isekai-en-US` and Chatterbox Turbo.
The adapter is the English prompt layer for the isekai packs: it teaches the
passes the genre's people, places, status windows and sounds, and keeps the
mechanics that depend on the language or the engine: the non-verbal vocabulary
is rendered from the active engine declaration (Chatterbox has native tags;
an engine without tags gets Rule 7 removed). No novel name, character or place
goes into it; book labels stay in the workspace's `assets/scene-map.json`.

## Files

| file | purpose |
| --- | --- |
| `adapter.json` | `{"pack": "", "language": "en-US", "engine": ""}` |
| `prompts/analyze.txt` | context and attribution template |
| `prompts/attribution-rules.txt` | English attribution rules 1–2 |
| `prompts/attribution-contract.txt` | English attribution output contract |
| `prompts/script.txt` | staging and full-script template |
| `prompts/repair.txt` | quotation-mark repair pass |
| `prompts/repair-judge.txt` | fidelity judge for the repair |
| `prompts/sound.txt` | sound pass: scene, music and spot sounds |
| `prompts/sound-cues.json` | deterministic cue list for the sound gate |

## `analyze.txt`

The context pass uses the template as written. The attribution pass uses the
same file with code-side overrides, plus the adapter's own
`attribution-rules.txt` (rules 1–2) and `attribution-contract.txt` (the output
contract). Adapters without those files (the `vi-VN` adapter and the test
fixtures) keep the code's built-in rules and contract.

- Opening: English fantasy isekai dramaturg; the chapter is English and is not
  translated. Proper nouns, game terms and braces stay exactly as written.
- INPUT 1 is the bible; INPUT 2 is the chapter (raw for the context pass, the
  prepared events for the attribution pass).
- The JSON shape: `title`, `atmosphere`, `roster`, `mentions`,
  `new_characters`, `new_aliases`.
- Rule 1: `mentions` is chapter-local evidence, not a speaker shortcut. Record
  exact name-bearing forms; omit pronouns, descriptions, and unstable titles or
  address terms. A vocative names the listener. A proper name the chapter uses
  goes in `mentions` even when it is also the canonical name.
- Rule 2: `new_characters` / `new_aliases` are proper names only. A known name
  with a title or decoration is the same person. An unnamed figure is
  `Anonymous`; a description of garb, body, age or species is not a name.
- Rule 3: `title` is a real 3–8 word English chapter title, Title Case, never a
  question, an exclamation, a lifted sentence, or a leading `Chapter N` /
  `Prologue N` / `Interlude N`. Source headings like `Prologue 1 – ...` are
  handled too. `roster` is the canonical cast list: proper names, `Narrator`
  when there is narration, and `Anonymous` only when an unnamed speaker speaks.
- Rule 4: `voice_hint` starts with its gender/age head, read from pronouns and
  nouns in the text, never guessed from a name; a recurring label is still a
  character; a garb/body/age description is not a name.
- Rule 5: a first-person viewpoint character is a character too. The `I` who
  speaks is the character whose status window the chapter shows; if the readout
  says `Name: Kaito`, the speaker is `Kaito`, and the narration's "my character
  Kaito" or "my avatar" names the same person. An isekai lead may wake up in a
  new body or game character: that body's name is still the name of the `I` who
  speaks. Never use `Protagonist`, `MC`, `Main Character`, `Hero` or `Princess`
  as a speaker; a title, rank or form of address is not a name. Status readouts
  (`Level:`, `HP:`, `MP:`, `Race:`, `Name:`, `Owner:`, `Title:`, `Skill:`,
  `Quest:`) are narration: the Narrator reads them. They are not a character;
  do not add a `System` speaker.
- Rule 6: an unnamed figure is `Anonymous`; never a generic noun. If the
  chapter names a character even once, use that name in the roster.

Code-side attribution behavior:

- The attribution opening and roster sentence are replaced in
  `digest/attribution.rs`; `TASK` is replaced with the contract task. The
  adapter's `attribution-rules.txt` replaces the whole rules 1–2 block
  (`1. mentions is chapter-local` to `3. TITLE:`) when present; otherwise the
  built-in Vietnamese rules are used. The adapter's `attribution-contract.txt`
  is inserted before `---CHAPTER---` when present; otherwise the built-in
  contract is used. `{content_language}` and `{excerpt}` are replaced in either
  contract.
- `attribution-rules.txt` and `attribution-contract.txt` are written for this
  English adapter (generic names such as `Kaito`, `Elara`, `House Ren`; no
  xianxia examples). The regression test
  `the_shipped_english_attribution_prompt_is_english_only` builds the prompt
  from the shipped adapter and asserts the English examples and no Vietnamese
  leftover.
- The attribution tests that use the real checkout layout
  (`the_quote_that_a_handoff_tag_belongs_to_says_so_itself`,
  `the_contract_says_which_string_a_speaker_is`) assert the adapter's English
  example.
- INPUT 2 is replaced with the prepared chapter: `narration_ids` (not yours to
  answer), `narration_events` (the same prose with `id` and `text`, for reading
  names, status readouts and context only), `dialogue_events`, and
  `thought_events`. Each answerable event carries `id`, `text`, `decided_by`,
  `previous_context` and `following_context`.
- `narration_events` is the prose the model may read without answering it. It
  was added because the attribution view previously exposed only narration
  IDs, so a status line such as `Name: Hiyuki` never reached the model and the
  lead's dialogue was labelled `Protagonist`.
- The contract defines `speakers`, `not_speech`, `new_characters`, `mentions`
  and the roster rules. `Anonymous` is one unnamed speaker, never a numbered
  character; dialogue never maps to `Narrator`; a quoted title/term goes in
  `not_speech`.
- Headlines are filtered by `is_headline` in `assemble/plan.rs`, which accepts
  `Chương`, `Chapter`, `Prologue` and `Interlude` headings. The staging prompt
  also tells the model to skip a headline event.

## `script.txt`

The automatic staging pass uses this template with code-side overrides; the
manual full-script prompt uses it as a raw-chapter template.

- INPUT 1: the bible. INPUT 2: the resolved cast (`roster`, `mentions`) and,
  when present, `fixed_speakers`; in the automatic pass this section is
  replaced with the cast and the immutable speaker map. INPUT 3: the prepared
  chapter events (kind, text); replaced in the automatic pass.
- Rules 1–3 (split on speaker turns, attribute by tags and context, Narrator
  for non-dialogue prose including status readouts) are replaced in the
  automatic staging pass with fixed-speaker staging rules: cover every event
  once in order; do not return `kind`, `speaker`, roster or attribution fields;
  narrate every word once; never include the source headline.
- Rule 4 stays in both flows: keep segments short for TTS (about 280
  characters or two sentences), split at sentence boundaries with the same
  `source_id`, the halves spell the event exactly, write `text` only on a
  split, and skip a headline event.
- Rule 5: copy verbatim; never change a spelling, curly apostrophe, combining
  mark, punctuation, name or meaning; `fixes` is always `[]`.
- Rule 6: keep the translation's register, honorifics, game terms and braced
  labels exactly as written.
- Rule 7: non-verbal sounds follow the active engine. `render_nonverbal`
  fills `{voice_tags}` from the engine's declaration when it has tags, and
  strips this whole section when the bound engine's non-verbal list is empty.
- The staging output contract is appended by code: only `segments`
  (`source_id`, `mood`, and `text` on a split) and `fixes: []`, with the mood
  palette rendered from the shared mixer table. `fixed_speakers` is attached by
  code.

## `sound.txt`

The sound pass is a separate call; the automatic staging pass leaves sound to
it.

- Placeholders: `{atmosphere}`, `{music_palette}`, `{scene_words}`,
  `{effect_tags}`, `{inject_sounds}`, `{staged_lines}`.
- Rules 8–10: one music token from the palette, carried forward and changed at
  feeling turns, with `none` used as a stretch; `scene` names the place from the
  PLACE word list plus the time of day when audible, carried forward, with a
  place word always present; `sound_after` / `stop_after` fire at seams, can
  name a comma-separated combo or a `tags:` query, and loops must be stopped and
  stay within the fifth-of-lines cap. Footsteps are movement, not a place.
- A chapter with 1–3 spot sounds is normal, but a chapter that stages a sound
  and places nothing has missed the rule. The LAST CHECK maps the staged verbs
  to the pack's sound names and says to use the closest name in the list if an
  example is not in the book's pool (for example `heal-light` from `arcane`,
  with no `holy-light` because sacred texture is not a sound).
- The `---STAGED LINES---` section is placed after `---SOUND OUTPUT CONTRACT---`
  so the `sound_rules` extraction (`---MUSIC PALETTE---` to
  `---SOUND OUTPUT CONTRACT---`) stays clean.

## `sound-cues.json`

The deterministic gate refuses a chapter whose prose stages a sound and whose
script places none; a missing file turns the gate off. The cues are sound-like
staged phrases (page turns, drawn blades, doors, cooking, impacts, magic), not
UI words such as "leveled up" or "the status window". The current list adds
safe door and draw variants: `drew his sword`, `drew her sword`, `drew the
sword`, `knocked on the door`, `knocked at the door`, `knocking at the`,
`closed the door`, `shut the door`.

## `repair.txt` and `repair-judge.txt`

Written for English isekai, not copied from another adapter. The repair pass
fixes speech quotation marks: missing or unbalanced marks, speech and
attribution run together, paragraph splits, and punctuation at the quote
boundary. It may not change words, names, speakers, meaning, curly apostrophes
inside words, or combining marks. Headings and status panels are not speech.
The judge compares original and repaired and refuses any word, name, speaker,
curly apostrophe or combining-mark change beyond quote marks, quote-boundary
punctuation, paragraph breaks and whitespace.

In an earlier run the repair changed curly quotation marks to straight ones;
the judge refused the edit, the pass re-asked, and the accepted script kept the
curly quotes. In the final run all three chapters' repairs were accepted. A
standalone reaction line (`Huh?!`) is spoken and gets quotation marks; a
reaction woven into narrated prose stays narration.

## How `digest` uses the files

`bm` runs digest through `bm run <workspace> --until digest.assemble` with the
core script packages under `library/scripts/`. The legacy adapter material
below was used by the removed `bm-inductor digest N --write`, which runs:

1. Repair: `repair.txt` and `repair-judge.txt`.
2. Attribution: `analyze.txt` with the code-side overrides, plus the adapter's
   `attribution-rules.txt` and `attribution-contract.txt` when present (else the
   built-in rules and contract).
3. Staging: `script.txt` with the code-side overrides and staging contract
   (sound left out).
4. Sound: `sound.txt`.

All overrides are section-bounded where the English wording differs, so the
adapter keeps the headings: attribution `INPUT 2 —` to `\nTASK:`, and rules 1–2
`1. mentions is chapter-local` to `3. TITLE:` when the adapter supplies
`attribution-rules.txt` (the built-in fallback uses `2. new_characters` as the
middle bound); staging `INPUT 2 —` to `\nINPUT 3 —`, `INPUT 3 —` to `\nTASK:`,
and rules `1. Split on speaker turns:` to `4. Keep segments short for TTS:`.
A digest run that reports `code-side override(s) did not match` means one of
those headings moved.

## Test run

Direct `digest 1 --write`, `2`, `3` with Gemini (the app was not started:
serve, worker and TUI were off; merge and render stayed off):

| chapter | lines | sound segments | roster | title |
| --- | --- | --- | --- | --- |
| 1 | 44 | 4 | Narrator, Hiyuki, Tengai | Awakening As A Vampire Princess |
| 2 | 43 | 0 | Narrator, Hiyuki, Tengai, Mikoto | The Awakening of the Vampire Princess |
| 3 | 35 | 1 | Narrator, Hiyuki, Tengai, Mikoto | The Embarrassing Bath With Tengai |

Each chapter reported `0 warnings`. The title, the exact split and the chosen
sound effects can vary between runs; the roster, the dropped headlines, the
narration-only status lines and the zero warnings are the invariants to check.
The `Prologue 1 – The Return` headline and the `Prologue 3` headline were
dropped, status readouts were spoken by `Narrator`, no `Protagonist`, `Princess`
or `System` speaker remained, `fixes` was `[]`, and curly quotes and the em dash
were preserved. Chapter 2 maps the mention `Princess` to `Hiyuki`; chapter 3
places `water-splash` and stops it.

The test workspace is `workspaces/vampire-princess-rose-colored-dream`. Its
`assets/pack.json` deps are the preset's four (`common`, `isekai`, `weapons`,
`arcane`) plus the six texture packs (`dark-fantasy`, `royal-court`,
`beastkin`, `dungeon`, `high-seas`, `sacred`). The workspace has copies of the
adapter prompts; copy `adapters/fantasy-isekai-en-US/prompts/*` into the
workspace after editing the adapter, or recreate the workspace.

The digest writes scripts only. The workspace cast is stored per adapter and
engine; keep the existing cast map when switching engines. The app's next
`serve`/worker run reconciles the cast and the bible.

## Preset switch

`profiles/presets.json` (now removed) had:

- `fantasy-isekai`: `pack: "isekai"`,
  `pack_deps: ["common", "isekai", "weapons", "arcane"]`,
  `adapter: "fantasy-isekai-en-US"`, `engine: "chatterbox"`.

No novel names go into the adapter; the book's labels stay in the workspace's
assets.
