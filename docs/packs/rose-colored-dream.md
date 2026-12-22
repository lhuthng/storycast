# Pack plan — Vampire Princess' Rose-colored Dream

> **Removed pipeline:** this is an authoring plan for the old pack pipeline.
> The commands below (`bm-inductor`, `bm-core` pack gates, `profile.sh`,
> `preset-publish.sh`, `add-sound.py`, `add-music.sh`) no longer exist. The
> plan is kept as reference only.

Source: the Re:Library translation, a prologue, six volumes and an extra, 235
entries in all. The story is an isekai/MMO reincarnation: a gamer wakes as the
vampire princess Hiyuki, ruler of the Crimson Demon Empire, with demon generals,
beastkin and demi-human followers, old game players, and a final god. The tone
is adventure, comedy, romance, court politics and war. It is not horror.

This file is the authoring plan for the packs. It does not add any pack. Build
the packs under `assets/_extends/`, then compose them in a workspace.

Every pack is general on purpose. None is named after a novel, so the same tree
serves any isekai or dark-fantasy book. The book supplies only its workspace
and its own scene labels.

## What to reuse

- `common` — world beds, weather, market, night, forest, temple hall, footsteps,
  doors, coins, and the 10 base moods.
- `weapons` — sword fights, arrows, impacts, blood, explosions.
- `magic` — only if its cultivation flavor fits. It has qi, formation, talisman
  and pill-furnace sounds. If that is wrong for this book, use `arcane` instead.
- Do **not** depend on `court-mystery`. It is a complete pack for a Japanese
  palace mystery, with its own court music, inquiry/illness moods and mix
  settings. Do not depend on `craft` either; this book has no apothecary arc.
- No voice packs. No `game-system` pack.

## Pack map

| Pack | Type | Deps | Story use |
| --- | --- | --- | --- |
| `isekai` | score pack | `common` | The score, palette and mix; any isekai book |
| `dark-fantasy` | texture | `common` | Demon Empire, Vampiric Duchy, Vol 5 |
| `royal-court` | texture | `common` | Amitia, Cardia, royal council, Vol 2 and 4 |
| `beastkin` | texture | `common` | Beast King tournament, Vol 3 |
| `dungeon` | texture | `common` | Labyrinth and adventurers, Vol 4 |
| `high-seas` | texture | `common` | Port City, pirates, Magic Ship, Vol 6 |
| `sacred` | texture | `common` | Holy City, world myth, final battle, Vol 6 |
| `arcane` | texture | `common` | Generic spells, if `magic` is not used |

A texture pack adds effects, injects, scene rules, aliases and reverb presets.
It does **not** add a `music_palette`, `layers`, `duck` or `pause`. The score
pack owns those.

## Shared rules

### Files in every pack

```
assets/_extends/<pack>/
  pack.json
  effect-pool.json
  inject-pool.json
  music-pool.json
  scene-map.json
  tag-aliases.json
  LICENSES.json
  RECORDING.md        # texture packs
  TRACKS.md           # the score pack only
  effects/
  injects/
  music/              # the score pack only
```

A texture pack's `pack.json` is one line:

```json
{ "deps": ["common"] }
```

Texture packs keep `music-pool.json` empty on purpose:

```json
{ "_note": "Empty on purpose: the score is the score pack's, not this texture pack's." }
```

### Packs before audio

A pack works with every clip pending. The registries name the takes and the
files are absent; the gate passes and prints the pending list. Crawl and digest
run now, because both read tags and names, never clips. Merge runs too: it warns
for each missing clip and leaves that sound silent.

### Audio spec

- Beds: `-26 LUFS`, `-3 dBTP`, mono 48 kHz, 64k mp3. Use
  `tools/add-sound.py --apply <pack> place <key> <clip...>`. The bed `shot` is
  a prompt for an AI music generator such as Suno. It names the room, the
  sounds, the instruments, the mood and the loop constraints. Do not put a
  broad genre sticker on a room it does not fit: `dark fantasy` on a harbor bed
  is false for `high-seas`, and it says less than the room does. A style word
  is allowed when it is true of the pack: `gothic` in `dark-fantasy`, `dark
  ambient` in `arcane`. Only `dark-fantasy` names the vampire vibe; the other
  packs name their own place and mood.
- Injects: `-20 LUFS`, `-3 dBTP`, mono 48 kHz, 64k mp3. Use
  `tools/add-sound.py --apply <pack> moment <key> <clip...>`. Its modes are
  `hit`, `overlap` and `trail`; a looped inject needs a manual `looped: true`
  entry in the pool.
- Music: use `tools/add-music.sh` with `--pool` and `--dest` pointing at the
  score pack. It normalizes to the current music house spec and registers the
  track. Do not hand-normalize unless you measure an existing track first. The
  script reads the `scene-map.json` beside the pool, so it sees the score
  pack's palette.
  If the mood is not in the palette yet, its warning is expected. Create
  `music/` before the first track; the script writes into it but does not create
  it. The pack gate is the real check.
- Music length: 110–202 s. Generate 3:00 or longer, crossfade the last 30 s onto
  the first, cut to 150 s. The loop recipe is in
  `assets/_extends/court-mystery/TRACKS.md`.
- Every music prompt ends with:
  `instrumental, no vocals, no lyrics, no vocal humming, no choir, no riser, no trailer drums, no big drop, seamless loop, 2 to 3 minutes`.

### Receipts

`LICENSES.json` is category-based, not per file. Copy the shape from
`assets/_extends/court-mystery/LICENSES.json`:

```json
{
  "background music (music/)": "AI-generated for this project; see the generating service's terms. The prompt used for each clip is in TRACKS.md.",
  "sound effects (effects/, injects/)": "AI-generated for this project; see the generating service's terms. The prompt used for each clip is in RECORDING.md."
}
```

`RECORDING.md` is the shot list: one row per clip with sound, shot, takes, date,
room, mic and raw file. Copy the table shape from
`assets/_extends/court-mystery/RECORDING.md`. The score pack's `TRACKS.md` is
the same for music, with the prompt and the loop recipe.

### Names and tags

- Keys are lowercase slugs: `gothic-throne-hall`, `bat-swarm`.
- Takes are `-1`, `-2`, `-3`.
- An inject name must not start with `tags:`.
- A rule names effect **tags**, never files.
- Do not duplicate a `common` key. `common` already has: `door-close`,
  `door-knock`, `coin`, `page-turn`, `pour`, `footstep-*`, `cloth-flutter`,
  `bell`, `howl`, `bark`, `metal-hit`, `sword-draw`, `thunder`, `water-splash`,
  `wood-break`, `wood-chop`, `crowd-cheer`, `crowd-laugh`, `body-thud`,
  `branch-rustle`, `broom-sweep`, `burp`, `cooking`, `food-prep`, `gulp`,
  `hoofbeats`, `rock-break`, `slap`, `snore`, `stomach-growl`, `swoosh`,
  `tree-hit`, `alarm-gong`, `boiling-water`, `fire-blast`, `flyby`.
- Do not duplicate a `weapons` key: `air-swing`, `arrow-twang`, `blood-spatter`,
  `blunt-impact`, `bone-crush`, `explosion`, `metal-clash`, `metal-punch`,
  `sword-slash`, `underwater-explosion`, `whip-crack`.
- If you keep `magic`, do not duplicate its keys either. The main ones are
  `fire-spell`, `ice-spell`, `light-spell`, `lightning-spell`, `shield-qi`,
  `blink-step`, `seal-shatter`, `curse-qi`, `heal-qi`, `force-qi`, `mind-probe`,
  `poison-mist`, `soul-tear`, `spirit-strike`, `sword-intent`, `talisman-burn`,
  `tribulation-bolt`, `water-spell`, `array-hum`, `crystal-qi`, `dan-formed`,
  `deep-qi`, `formation-light`, `frost-bind`, `metal-resonance`, `mystic-hum`,
  `qi-devour`, `qi-release`, `razor-qi`, `rising-qi`.

### Gates

The pack gate checks every pack in `assets/_extends/`:

- Every palette mood except `none` must be answered by a track. A texture pack
  ships no music, so this gate is skipped for it; the score pack must answer
  every mood.
- Every rule's effect tag set must have a bed with at least one matching tag.
- Every pool entry must have takes, and a sound must be either fully present or
  fully pending.
- An inject name must not start with `tags:`.

Run it after each pack:

```sh
cargo test --manifest-path backend/Cargo.toml -p bm-core --test pack_gates -- --nocapture
```

### Rule order

Rules are first-match-wins. The composed order is:

1. The workspace's own rules.
2. The strongest root in `pack_deps`, then the next strongest, down to
   `common`.

`pack_deps` is weakest first, so its last root is the strongest. `common` is
always the weakest, so its rules come last. The workspace's own map is where a
book's labels go; a general pack keeps only general words. A re-resolve appends
the deps behind the workspace's own rules and keeps them.

## `dark-fantasy`

Gothic castles, crypts, night cities and vampire manors. Dark and elegant, not
horror. Any dark-fantasy book can use it. Deps: `common`.

### Beds

| key | tags | takes | dur | shot |
| --- | --- | --- | --- | --- |
| `gothic-throne-hall` | throne, hall, gothic, stone, vast, dark, court | 2 | 75 s | gothic throne hall ambience, low cello drone, distant stone reverb, cold air, dark elegant, instrumental, no vocals, no drums, seamless loop |
| `castle-corridor` | castle, corridor, stone, indoor, cold, empty | 2 | 75 s | gothic castle corridor, low wind, distant footsteps, faint cello harmonic, empty and formal, instrumental, no vocals, no drums, seamless loop |
| `crypt` | crypt, tomb, underground, stone, cold, drip, dark | 2 | 75 s | buried crypt ambience, deep sub drone, slow water drips, stone room tone, patient and close, instrumental, no vocals, no drums, seamless loop |
| `demon-city-night` | demon-city, demon, night, street, distant, crowd, dark | 2 | 75 s | gothic demon city at night, distant crowd murmur, low strings, cold wind, alive but unfriendly, instrumental, no clear voices, no drums, seamless loop |
| `demon-courtyard` | castle, courtyard, outdoor, stone, guards, night | 2 | 75 s | gothic demon castle courtyard at night, cold wind, banner flap, low brass drone, guarded and waiting, instrumental, no vocals, no drums, seamless loop |
| `blood-moon-garden` | garden, night, blood-moon, roses, wind, outdoor, calm | 2 | 75 s | gothic rose garden under a blood moon, soft wind, insects, distant fountain, low harp harmonics, beautiful and sad, instrumental, no vocals, no drums, seamless loop |
| `vampire-manor-room` | manor, room, indoor, velvet | 2 | 75 s | velvet vampire manor drawing room, low fireplace, clock tick, warm cello drone, rich and secretive, instrumental, no vocals, no drums, seamless loop |

### Injects

| key | tags | mode | level | dur | shot |
| --- | --- | --- | --- | --- | --- |
| `bat-swarm` | bats, swarm, wings, flight, night | overlap | 0.5 | 2.0 s | many small wings passing, no screech — sudden, close, then gone |
| `coffin-lid` | coffin, lid, stone, wood, open, close, heavy | hit | 0.7 | 1.2 s | a heavy lid shifted and set back — old stone, a sealed room, a deliberate move |
| `goblet-set` | goblet, cup, metal, set-down, table, wine | hit | 0.5 | 0.6 s | a metal cup set on a table — polite, sharp, a pause in talk |
| `blood-drip` | blood, drip, liquid, wet, slow | trail | 0.4 | 2.0 s | slow drops into a shallow pool — intimate, cold, patient |
| `vampire-bite` | bite, fangs, neck, blood, feeding | hit | 0.6 | 1.0 s | a short bite and a breath, not gory — close, quiet, a line crossed |
| `claw-rake` | claw, rake, stone, metal, scratch | hit | 0.6 | 0.7 s | claws dragged across stone — sharp, fast, a warning |
| `dark-mist` | mist, smoke, dark, magic, appear, vanish | overlap | 0.45 | 2.0 s | a soft rush of air and smoke — a presence arriving, not a spell |
| `raven-caw` | raven, crow, caw, bird, ominous | hit | 0.4 | 1.0 s | one raven, close, then gone — a bad sign, dry, outside |
| `heavy-door-creak` | door, creak, hinge, old, open, heavy | trail | 0.5 | 2.0 s | an old iron hinge under a heavy door — slow, heavy, someone entering |

### Rules

| match | effect tags | level | reverb |
| --- | --- | --- | --- |
| demon throne room, vampire throne room, gothic throne room, audience chamber, round table | throne, hall | 0.14 | gothic-hall |
| demon castle corridor, castle corridor, castle hallway, long gallery | castle, corridor | 0.12 | stone-corridor |
| demon courtyard, demon castle yard, demon parade ground | castle, courtyard | 0.12 | stone-city |
| crypt, catacomb, tomb, mausoleum | crypt | 0.16 | crypt |
| demon city, demon capital, demon district, demon street | demon-city | 0.14 | stone-city |
| blood moon, rose garden, night garden, blood moon terrace | garden, night | 0.12 | garden-night |
| vampire manor, vampire estate, manor, drawing room | manor | 0.10 | velvet-room |

### Reverb presets

| name | chain |
| --- | --- |
| `gothic-hall` | `aecho=0.8:0.9:120|240:0.12|0.07,lowpass=f=3000,alimiter=limit=0.9` |
| `stone-corridor` | `aecho=0.8:0.7:70|150:0.14|0.08,lowpass=f=3600,alimiter=limit=0.9` |
| `crypt` | `aecho=0.8:0.6:90|180:0.18|0.1,lowpass=f=2400,alimiter=limit=0.9` |
| `stone-city` | `aecho=0.8:0.7:100|200:0.1|0.06,lowpass=f=3200,alimiter=limit=0.9` |
| `garden-night` | `aecho=0.8:0.7:60|130:0.16|0.1,highpass=f=180,alimiter=limit=0.9` |
| `velvet-room` | `aecho=0.8:0.5:35|75:0.12|0.08,lowpass=f=2800,alimiter=limit=0.9` |

### Aliases

```json
"effect": {
  "throne-room": "throne",
  "great-hall": "hall",
  "catacomb": "crypt",
  "demon-street": "demon-city",
  "rose-garden": "garden",
  "estate": "manor"
},
"sound": {
  "bats": "bat-swarm",
  "coffin": "coffin-lid",
  "goblet": "goblet-set",
  "fangs": "vampire-bite",
  "claw": "claw-rake",
  "mist": "dark-mist",
  "raven": "raven-caw",
  "door-creak": "heavy-door-creak"
}
```

## `royal-court`

Palaces, marble halls, royal councils and banquets. The human kingdom of Amitia
and its capital Cardia in this book. Deps: `common`.

### Beds

| key | tags | takes | dur | shot |
| --- | --- | --- | --- | --- |
| `audience-hall` | audience, palace, hall, marble, throne, court, vast, formal | 2 | 75 s | royal court audience hall, marble, distant door, low strings, bright cold reverb, ceremonial, instrumental, no vocals, no drums, seamless loop |
| `marble-corridor` | palace, corridor, marble, indoor, empty, formal | 2 | 75 s | royal palace marble corridor, distant guard steps, low room tone, clean and official, instrumental, no vocals, no drums, seamless loop |
| `banquet-hall` | banquet, hall, feast, crowd, indoor, warm, nobles | 2 | 75 s | royal court banquet hall from the edge, warm crowd murmur, low strings, cups, polite and crowded, instrumental, no clear voices, no drums, seamless loop |
| `royal-garden` | garden, palace, outdoor, day, fountain, formal | 2 | 75 s | royal palace garden, fountain, distant birds, soft strings, ordered and calm, instrumental, no vocals, no drums, seamless loop |
| `war-room` | war-room, war, council, room, indoor, maps, tense | 2 | 75 s | royal war room, small stone room, low fire, paper, low cello drone, serious and close, instrumental, no vocals, no drums, seamless loop |
| `castle-courtyard` | castle, courtyard, outdoor, stone, guards, day | 2 | 75 s | royal castle courtyard, banner in wind, distant guards, low brass, open and tense, instrumental, no vocals, no drums, seamless loop |

### Injects

| key | tags | mode | level | dur | shot |
| --- | --- | --- | --- | --- | --- |
| `heavy-door` | door, heavy, wood, iron, open, close | hit | 0.7 | 1.2 s | a heavy door pulled open and shut — weight, authority, a room sealed off |
| `armored-steps` | armor, footsteps, metal, guard, march, stone | trail | 0.5 | 2.0 s | a guard walking in plate, a short pass — measured, heavy, official |
| `goblet-toast` | goblet, glass, toast, clink, banquet | hit | 0.5 | 0.6 s | two cups meeting once — friendly, formal, a promise |
| `banner-flap` | banner, flag, cloth, wind, courtyard | overlap | 0.35 | 1.0 s | a heavy banner lifting in wind — public, restless, above the crowd |
| `crown-set` | crown, metal, set-down, table, ceremony | hit | 0.5 | 0.5 s | a crown set on a table — quiet power, a ceremony paused |
| `scepter-tap` | scepter, staff, tap, stone, ceremony | hit | 0.5 | 0.4 s | a staff tapped once on stone — attention, order, a room going quiet |
| `carriage-arrive` | carriage, wheels, horse, arrive, cobblestone, courtyard | trail | 0.6 | 4.0 s | wheels on cobbles, a horse slowed, a stop — arrival, importance, a held breath |
| `scroll-unroll` | scroll, paper, unroll, decree, ceremony | overlap | 0.4 | 1.2 s | a wax seal broken, a scroll opened — official, final, a word about to land |
| `court-murmur` | crowd, murmur, court, nobles, indoor | overlap | 0.3 | 10.0 s | a room of low talk, no words clear — crowded, watchful, many small plans |

### Rules

| match | effect tags | level | reverb |
| --- | --- | --- | --- |
| imperial throne room, royal audience hall, palace great hall, audience hall | audience, hall | 0.14 | marble-hall |
| palace corridor, marble corridor, palace gallery, palace hallway | corridor | 0.10 | marble-corridor |
| royal banquet, palace feast, palace ballroom, royal reception | banquet | 0.16 | banquet-hall |
| royal garden, palace garden, palace fountain | garden | 0.12 | garden-day |
| war room, council chamber, strategy room | war-room | 0.12 | war-room |
| courtyard, castle yard, parade ground | courtyard | 0.12 | courtyard |

### Reverb presets

| name | chain |
| --- | --- |
| `marble-hall` | `aecho=0.8:0.9:110|210:0.1|0.06,lowpass=f=3200,alimiter=limit=0.9` |
| `marble-corridor` | `aecho=0.8:0.8:80|160:0.12|0.07,lowpass=f=3400,alimiter=limit=0.9` |
| `banquet-hall` | `aecho=0.8:0.7:50|110:0.1|0.06,lowpass=f=3000,alimiter=limit=0.9` |
| `garden-day` | `aecho=0.8:0.6:45|95:0.08|0.05,highpass=f=200,alimiter=limit=0.9` |
| `war-room` | `aecho=0.8:0.5:30|65:0.08|0.05,lowpass=f=2800,alimiter=limit=0.9` |
| `courtyard` | `aecho=0.8:0.7:70|140:0.12|0.07,highpass=f=160,alimiter=limit=0.9` |

### Aliases

```json
"effect": {
  "ballroom": "banquet",
  "feast-hall": "banquet",
  "castle-yard": "courtyard"
},
"sound": {
  "guards": "armored-steps",
  "toast": "goblet-toast",
  "flag": "banner-flap",
  "carriage": "carriage-arrive",
  "decree": "scroll-unroll",
  "murmur": "court-murmur"
}
```

## `beastkin`

A tribal beastkin land: a succession tournament, the shrine and the village.
Deps: `common`.

### Beds

| key | tags | takes | dur | shot |
| --- | --- | --- | --- | --- |
| `beast-village` | village, beastkin, tribal, outdoor, day, settlement | 2 | 75 s | tribal beast village, animals, low fire, soft distant hand drums, rough and warm, instrumental, no vocals, no clear beat, seamless loop |
| `totem-shrine` | shrine, totem, tribal, outdoor, sacred, beast | 2 | 75 s | tribal totem shrine, wind, distant drum, low bone flute drone, old and sacred, instrumental, no vocals, no clear beat, seamless loop |
| `arena-crowd` | arena, crowd, tournament, outdoor, cheering, stone | 2 | 75 s | beast kingdom stone arena, distant stomping, low brass, hot and wild, instrumental, no clear voices, no clear beat, seamless loop |
| `jungle-night` | night, forest, insects, wild, outdoor | 2 | 75 s | hot jungle night, insects, distant animal, low flute drone, dense and watchful, instrumental, no vocals, no drums, seamless loop |
| `beast-king-hall` | hall, tribal, throne, bone, fur, indoor, chief, chief-hall | 2 | 75 s | smoky tribal longhouse, low fire, bone and fur, deep slow drum, heavy and proud, instrumental, no vocals, no clear beat, seamless loop |

### Injects

| key | tags | mode | level | dur | shot |
| --- | --- | --- | --- | --- | --- |
| `war-drum` | drum, war, tribal, deep, pulse | hit | 0.8 | 2.0 s | one deep drum pattern, then stop — command, heat, a challenge |
| `tribal-horn` | horn, tribal, call, beast, war | hit | 0.7 | 2.5 s | a long horn call, one breath — wild, public, a signal |
| `beast-roar` | roar, beast, lion, tiger, monster, loud | hit | 0.8 | 2.0 s | a big cat roar, close, not a scream — power, threat, a body behind it |
| `claw-swipe` | claw, swipe, slash, beast, attack | hit | 0.6 | 0.6 s | claws through air and a hard surface — fast, violent, a near miss |
| `arena-gate` | gate, arena, open, heavy, wood, iron | hit | 0.7 | 2.0 s | a barred gate lifted and swung open — heavy, official, the fight about to start |
| `bone-rattle` | bone, rattle, tribal, ornament, shake | overlap | 0.4 | 1.0 s | a bone ornament shaken once — tribal, dry, a small warning |
| `torch-grab` | torch, fire, grab, light, night | overlap | 0.4 | 0.8 s | a torch pulled from a bracket — quick, practical, light in hand |
| `beast-snarl` | snarl, growl, beast, threat, close | hit | 0.5 | 1.2 s | a low snarl at arm's length — close, personal, a line not to cross |

### Rules

| match | effect tags | level | reverb |
| --- | --- | --- | --- |
| arena, colosseum, tournament, fighting ring | arena, crowd | 0.16 | arena |
| totem shrine, beast shrine, totem ground | shrine, totem | 0.14 | shrine |
| beast village, beastkin village, tribal village | village, tribal | 0.12 | village |
| jungle, beast forest, beast wilds | wild | 0.14 | jungle |
| chief hall, beast king hall, longhouse | chief-hall | 0.12 | longhouse |

### Reverb presets

| name | chain |
| --- | --- |
| `arena` | `aecho=0.8:0.8:90|180:0.1|0.06,lowpass=f=3200,alimiter=limit=0.9` |
| `shrine` | `aecho=0.8:0.7:60|130:0.14|0.08,highpass=f=180,alimiter=limit=0.9` |
| `village` | `aecho=0.8:0.5:40|85:0.08|0.05,lowpass=f=3000,alimiter=limit=0.9` |
| `jungle` | `aecho=0.8:0.6:50|110:0.1|0.06,highpass=f=200,alimiter=limit=0.9` |
| `longhouse` | `aecho=0.8:0.6:35|75:0.1|0.06,lowpass=f=2600,alimiter=limit=0.9` |

### Aliases

```json
"effect": {
  "colosseum": "arena",
  "tournament-grounds": "arena",
  "totem-ground": "shrine",
  "beastkin-village": "village",
  "deep-forest": "wild",
  "longhouse": "chief-hall"
},
"sound": {
  "drum": "war-drum",
  "horn": "tribal-horn",
  "roar": "beast-roar",
  "claw": "claw-swipe",
  "gate": "arena-gate",
  "bones": "bone-rattle",
  "torch": "torch-grab",
  "snarl": "beast-snarl"
}
```

## `dungeon`

Dungeons, ruins and the adventurer guild. Deps: `common`.

### Beds

| key | tags | takes | dur | shot |
| --- | --- | --- | --- | --- |
| `dungeon-corridor` | dungeon, corridor, stone, underground, dark, empty | 2 | 75 s | old stone dungeon corridor, stone drips, far draft, low sub drone, narrow and lost, instrumental, no vocals, no drums, seamless loop |
| `ruined-chamber` | ruin, chamber, stone, broken, underground, dust | 2 | 75 s | dusty abandoned ruin, broken chamber, rubble, slow draft, low cello harmonic, open and sad, instrumental, no vocals, no drums, seamless loop |
| `underground-water` | underground, water, drip, pool, cave, dark | 2 | 75 s | cold underground cave, still pool, slow water drops, deep sub drone, cold and patient, instrumental, no vocals, no drums, seamless loop |
| `guild-hall` | guild, hall, indoor, adventurers, crowd, wood | 2 | 75 s | adventurer guild hall, timber, low talk, door, warm lute drone, busy and friendly, instrumental, no clear voices, no drums, seamless loop |

### Injects

| key | tags | mode | level | dur | shot |
| --- | --- | --- | --- | --- | --- |
| `trap-click` | trap, click, mechanism, stone, trigger | hit | 0.5 | 0.4 s | one stone plate and a metal click — sharp, small, too late |
| `stone-grind` | stone, grind, door, mechanism, heavy | trail | 0.6 | 2.5 s | a stone door dragged open — heavy, slow, a secret giving way |
| `chain-rattle` | chain, rattle, metal, dungeon, pull | overlap | 0.4 | 1.5 s | a chain pulled and dropped — cold, heavy, a prisoner or a gate |
| `chest-open` | chest, open, wood, hinge, treasure | hit | 0.6 | 1.2 s | a lid unlatched and lifted — careful, bright, a reward |
| `torch-whoosh` | torch, fire, whoosh, light, dungeon | overlap | 0.4 | 0.8 s | a torch pulled from a bracket — quick, warm, a small courage |
| `monster-growl` | monster, growl, beast, dark, threat | hit | 0.5 | 1.5 s | a low growl from a side passage — close, unseen, a warning |
| `rubble-fall` | rubble, stone, fall, collapse, dust | hit | 0.7 | 1.8 s | a small ceiling fall, then dust — sudden, dry, a near miss |

### Rules

| match | effect tags | level | reverb |
| --- | --- | --- | --- |
| labyrinth, dungeon, maze | dungeon, corridor | 0.14 | dungeon |
| ruin, ruins, ancient chamber | ruin, chamber | 0.14 | ruin |
| underground, cavern, grotto, pool | underground, water | 0.12 | cavern |
| guild, adventurer guild, guild hall | guild | 0.12 | guild-hall |

### Reverb presets

| name | chain |
| --- | --- |
| `dungeon` | `aecho=0.8:0.8:100|200:0.16|0.09,lowpass=f=2600,alimiter=limit=0.9` |
| `ruin` | `aecho=0.8:0.7:80|170:0.14|0.08,lowpass=f=2800,alimiter=limit=0.9` |
| `cavern` | `aecho=0.8:0.9:130|260:0.18|0.1,lowpass=f=2200,alimiter=limit=0.9` |
| `guild-hall` | `aecho=0.8:0.5:40|90:0.08|0.05,lowpass=f=3000,alimiter=limit=0.9` |

### Aliases

```json
"effect": {
  "maze": "dungeon",
  "catacombs": "dungeon",
  "ancient-ruins": "ruin",
  "grotto": "underground",
  "adventurers-guild": "guild"
},
"sound": {
  "trap": "trap-click",
  "mechanism": "stone-grind",
  "chains": "chain-rattle",
  "treasure": "chest-open",
  "torch": "torch-whoosh",
  "growl": "monster-growl",
  "collapse": "rubble-fall"
}
```

## `high-seas`

The port city, the pirate ships, the sea storm and the Magic Ship. Deps:
`common`.

### Beds

| key | tags | takes | dur | shot |
| --- | --- | --- | --- | --- |
| `harbor-docks` | harbor, dock, port, gulls, crowd, day | 2 | 75 s | working harbor dock, gulls, ropes, far bell, low strings, open and salty, instrumental, no vocals, no drums, seamless loop |
| `ship-deck` | ship, deck, creak, wind, wood | 2 | 75 s | wooden ship deck at sea, rigging creak, water, low accordion drone, moving and tight, instrumental, no vocals, no drums, seamless loop |
| `open-sea` | open-sea, waves, wind, calm, day | 2 | 75 s | wide open sea, steady wind, low string pad, wide and lonely, instrumental, no vocals, no drums, seamless loop |
| `sea-storm` | storm, sea-storm, ship, wind, rain, waves | 2 | 75 s | storm at sea, rain, hull strain, low brass drone, loud and violent, instrumental, no vocals, no drums, seamless loop |
| `port-tavern` | tavern, port, indoor, crowd, warm, sailors | 2 | 75 s | low-beamed port tavern, cups, fire, low fiddle drone, warm and crowded, instrumental, no clear voices, no drums, seamless loop |

### Injects

| key | tags | mode | level | dur | shot |
| --- | --- | --- | --- | --- | --- |
| `ship-bell` | bell, ship, signal, metal, deck | hit | 0.6 | 1.5 s | one ship's bell, close — clear, official, a warning or a welcome |
| `rope-creak` | rope, creak, ship, tension, wood | trail | 0.4 | 2.0 s | a rope under load, a slow creak — strain, patience, a ship working |
| `sail-snap` | sail, snap, cloth, wind, ship | hit | 0.6 | 1.0 s | a sail filling hard once — sudden, powerful, the wind taking hold |
| `anchor-chain` | anchor, chain, metal, drop, ship | hit | 0.7 | 2.0 s | a chain run out and a heavy stop — final, heavy, a place chosen |
| `cannon-fire` | cannon, fire, explosion, ship, battle | hit | 0.9 | 2.0 s | one cannon, close, with a tail — loud, violent, a fight begun |
| `hull-splinter` | hull, wood, splinter, crash, ship | hit | 0.7 | 1.5 s | a shot hitting the hull, wood breaking — close, dangerous, the sea coming in |
| `gull-cry` | gull, bird, cry, sea, dock | hit | 0.4 | 1.0 s | two gulls, close, then away — open, ordinary, a little free |
| `boarding-hook` | hook, board, ship, metal, grapple | hit | 0.6 | 1.0 s | a hook thrown, biting wood, a rope pulled — close, rough, a fight at hand |

### Rules

| match | effect tags | level | reverb |
| --- | --- | --- | --- |
| sailor tavern, port tavern, dock tavern | tavern | 0.14 | tavern |
| harbor, dock, port, pier | harbor, dock | 0.14 | harbor |
| ship, deck, galleon, vessel | ship, deck | 0.14 | deck |
| sea storm, storm at sea, tempest | sea-storm | 0.20 | storm |
| sea, ocean, open water | open-sea | 0.12 | sea |

### Reverb presets

| name | chain |
| --- | --- |
| `harbor` | `aecho=0.8:0.6:50|110:0.08|0.05,highpass=f=180,alimiter=limit=0.9` |
| `deck` | `aecho=0.8:0.5:30|65:0.08|0.05,lowpass=f=3200,alimiter=limit=0.9` |
| `sea` | `aecho=0.8:0.7:80|160:0.1|0.06,highpass=f=200,alimiter=limit=0.9` |
| `storm` | `aecho=0.8:0.8:100|200:0.12|0.07,lowpass=f=3000,alimiter=limit=0.9` |
| `tavern` | `aecho=0.8:0.5:35|75:0.08|0.05,lowpass=f=2800,alimiter=limit=0.9` |

### Aliases

```json
"effect": {
  "docks": "harbor",
  "pier": "harbor",
  "galleon": "ship",
  "ocean": "open-sea",
  "tempest": "sea-storm",
  "sailor-tavern": "tavern"
},
"sound": {
  "ropes": "rope-creak",
  "sail": "sail-snap",
  "anchor": "anchor-chain",
  "cannon": "cannon-fire",
  "splinter": "hull-splinter",
  "gulls": "gull-cry",
  "grapple": "boarding-hook"
}
```

## `sacred`

A cathedral, a holy city, a sanctuary and the celestial realm. Deps: `common`.

### Beds

| key | tags | takes | dur | shot |
| --- | --- | --- | --- | --- |
| `cathedral-nave` | cathedral, nave, church, stone, vast, holy, indoor | 2 | 75 s | holy city cathedral, vast stone nave, far door, low organ drone, cold and holy, instrumental, no vocals, no drums, seamless loop |
| `holy-plaza` | plaza, holy, outdoor, crowd, day, stone | 2 | 75 s | sunlit holy city, wide stone plaza, distant crowd, bells, low strings, bright and public, instrumental, no clear voices, no drums, seamless loop |
| `sanctuary` | sanctuary, holy, indoor, altar, candle | 2 | 75 s | small altar sanctuary, candles, low organ, warm and safe, instrumental, no vocals, no drums, seamless loop |
| `celestial-realm` | celestial, heaven, divine, otherworld, vast, light | 2 | 75 s | endless celestial realm, slow wind, high string pad, endless and calm, instrumental, no vocals, no drums, seamless loop |

### Injects

| key | tags | mode | level | dur | shot |
| --- | --- | --- | --- | --- | --- |
| `church-bell` | bell, church, cathedral, toll, holy | hit | 0.7 | 3.0 s | one deep bell, a long tail — solemn, public, a call to gather |
| `censer-swing` | censer, chain, swing, incense, holy | trail | 0.4 | 2.0 s | a censer swung, a chain, a soft pass — ritual, slow, a room at prayer |
| `relic-chime` | relic, chime, holy, magic, light | hit | 0.5 | 1.5 s | a small metal chime, one strike — old, precious, a small miracle |
| `kneel-stone` | kneel, stone, cloth, prayer, holy | overlap | 0.35 | 1.0 s | cloth and a knee on stone — humble, quiet, a body lowering |
| `holy-light` | holy, light, divine, burst, magic | hit | 0.7 | 2.0 s | a soft rush of light, no voices — warm, sudden, a blessing |
| `divine-seal-break` | seal, break, divine, stone, magic | hit | 0.8 | 2.5 s | a stone seal cracking, then a low release — old, final, a door opening |
| `wing-flap` | wing, feather, flap, divine, flight | overlap | 0.4 | 1.0 s | one large wingbeat, close — huge, soft, not of this room |

### Rules

| match | effect tags | level | reverb |
| --- | --- | --- | --- |
| cathedral, church, nave, chapel | cathedral, nave | 0.16 | cathedral |
| holy city, holy plaza, temple square | plaza, holy | 0.14 | plaza |
| sanctuary, altar, inner sanctum | sanctuary | 0.12 | sanctuary |
| heaven, celestial, divine realm, world myth | celestial | 0.18 | celestial |

### Reverb presets

| name | chain |
| --- | --- |
| `cathedral` | `aecho=0.8:0.9:140|280:0.14|0.08,lowpass=f=3000,alimiter=limit=0.9` |
| `plaza` | `aecho=0.8:0.7:90|180:0.1|0.06,highpass=f=180,alimiter=limit=0.9` |
| `sanctuary` | `aecho=0.8:0.6:50|110:0.1|0.06,lowpass=f=2800,alimiter=limit=0.9` |
| `celestial` | `aecho=0.8:0.9:160|320:0.16|0.09,highpass=f=250,alimiter=limit=0.9` |

### Aliases

```json
"effect": {
  "chapel": "cathedral",
  "temple-square": "plaza",
  "inner-sanctum": "sanctuary"
},
"sound": {
  "censer": "censer-swing",
  "relic": "relic-chime",
  "prayer": "kneel-stone",
  "seal": "divine-seal-break",
  "wings": "wing-flap"
}
```

## `arcane` (optional)

Generic Western fantasy magic, if `magic` sounds too much like cultivation.
Deps: `common`. Use `arcane` **or** `magic`, not both.

### Beds

| key | tags | takes | dur | shot |
| --- | --- | --- | --- | --- |
| `summoning-chamber` | summoning, chamber, circle, magic, indoor, stone | 2 | 75 s | arcane stone summoning chamber, low hum, draft, dark ambient drone, charged and closed, instrumental, no vocals, no drums, seamless loop |
| `arcane-library` | library, arcane, indoor, books, magic | 2 | 75 s | old arcane library, tall shelves, page turn, far step, low harp drone, quiet and old, instrumental, no vocals, no drums, seamless loop |
| `ritual-circle` | ritual, circle, magic, outdoor, night, runes | 2 | 75 s | arcane night ritual circle, low hum, fire, dark ambient drone, open and dangerous, instrumental, no vocals, no drums, seamless loop |
| `wizard-tower` | arcane, tower, indoor, stone, books, magic | 2 | 75 s | round wizard tower room, high window wind, low string drone, high and strange, instrumental, no vocals, no drums, seamless loop |

### Injects

| key | tags | mode | level | dur | shot |
| --- | --- | --- | --- | --- | --- |
| `fire-bolt` | fire, bolt, spell, magic, impact | hit | 0.8 | 1.5 s | a fire spell leaving a hand, then a hit — fast, hot, a fight |
| `lightning-bolt` | lightning, bolt, spell, magic, thunder | hit | 0.8 | 1.2 s | a close crack, a short tail — sudden, bright, a strike |
| `frost-burst` | frost, ice, burst, spell, magic | hit | 0.7 | 1.2 s | ice forming fast, a hard crack — cold, sharp, a trap |
| `barrier-form` | barrier, shield, magic, form, hum | overlap | 0.5 | 2.0 s | a low hum, a wall of air — steady, protective, a held line |
| `teleport` | teleport, blink, magic, appear, vanish | hit | 0.6 | 1.0 s | a short rush, then air — sudden, clean, a body gone |
| `summon` | summon, magic, circle, appear, creature | trail | 0.6 | 3.0 s | a circle rising, a low call, a shape arriving — slow, strange, a presence |
| `curse` | curse, dark, magic, hex, whisper | hit | 0.6 | 2.0 s | a low wordless breath, a dark pulse — quiet, wrong, a line crossed |
| `blood-magic` | blood, magic, dark, spell, pulse | hit | 0.7 | 2.0 s | a wet pulse, a low tone — intimate, dark, a price paid |
| `heal-light` | heal, light, magic, restore, glow | overlap | 0.5 | 2.0 s | a soft rise, a warm shimmer — gentle, warm, a body mending |
| `arcane-blast` | arcane, blast, magic, force, impact | hit | 0.8 | 1.5 s | a force wave, a hard hit — loud, direct, a fight |

### Rules

| match | effect tags | level | reverb |
| --- | --- | --- | --- |
| summoning, ritual, magic circle | summoning, circle | 0.16 | ritual |
| library, archive, scriptorium | library | 0.10 | library |
| enchanted, arcane, wizard tower | arcane, tower | 0.12 | tower |

### Reverb presets

| name | chain |
| --- | --- |
| `ritual` | `aecho=0.8:0.8:90|180:0.14|0.08,lowpass=f=3000,alimiter=limit=0.9` |
| `library` | `aecho=0.8:0.5:35|75:0.08|0.05,lowpass=f=2800,alimiter=limit=0.9` |
| `tower` | `aecho=0.8:0.8:110|220:0.12|0.07,lowpass=f=3200,alimiter=limit=0.9` |

### Aliases

```json
"effect": {
  "magic-circle": "summoning",
  "wizard-tower": "arcane",
  "archive": "library"
},
"sound": {
  "lightning": "lightning-bolt",
  "ice": "frost-burst",
  "shield": "barrier-form",
  "blink": "teleport",
  "summoning": "summon",
  "hex": "curse",
  "blood-spell": "blood-magic",
  "heal": "heal-light"
}
```

## `isekai` (the score pack)

This is the general score pack. It carries the score, the new moods and the mix
settings, and it names no book. Deps:

```json
{ "deps": ["common"] }
```

The texture packs compose beside it, not under it. If you keep `magic` instead
of `arcane`, name `magic` in the preset's `pack_deps`. Do not use both.

### Palette

The table below is the composed palette. `isekai/scene-map.json` holds only the
five new keys; `common` supplies the first ten and the merge fills them in.
Every value except `none` needs at least one track.

| mood | tags | note |
| --- | --- | --- |
| `quiet` | soft, calm | low and unobtrusive under narration |
| `warm` | warm, indoor | a hearth, a manor room, a tavern |
| `busy` | market, busy | a capital street or a port market |
| `battle` | battle, intense | a real fight, not a duel of words |
| `grand` | energetic, upbeat | a triumph, a procession, an army |
| `sad` | sad, sorrow | loss and mourning |
| `romantic` | romantic | a tender scene, a ballroom |
| `playful` | playful, light | the narrator's panic and the comedy |
| `tense` | tense, uneasy | an ambush, a hidden enemy |
| `gothic` | gothic, elegant, dark | dark elegance, NOT horror, which is `tense` |
| `royal` | royal, court, ceremonial, palace | ceremony and authority, NOT triumph, which is `grand` |
| `sacred` | sacred, holy, cathedral, reverent | reverence and light, NOT power, which is `grand` |
| `intrigue` | intrigue, scheming, conspiracy | a plan forming behind courtesy, NOT fear, which is `tense` |
| `adventure` | adventure, sea, journey, swashbuckling | motion and discovery, NOT combat, which is `battle` |
| `none` | — | no music |

`none` is `[]` in JSON, not `—`; the table uses `—` only for readability.

### Score

Two takes per mood is the target: 28 tracks. One take is acceptable for a mood
that appears in only a few chapters. The palette table is the target, not the
first build: add a value only when its tracks exist, because the gate refuses a
mood with no track.

| key | mood | tags | prompt direction |
| --- | --- | --- | --- |
| `candlelit-chamber` | quiet | soft, calm | solo harp, soft strings, a low room tone, sparse |
| `empty-castle` | quiet | soft, calm | distant low strings, a slow air, a cold stone room |
| `hearth-manor` | warm | warm, indoor | lute, warm strings, a low fire, unhurried |
| `tavern-warm` | warm | warm, indoor | fiddle, low strings, a room of low talk, no voices |
| `capital-market` | busy | market, busy | lively strings, flute, distant crowd, a forward walk |
| `port-market` | busy | market, busy | accordion, strings, gulls, a working dock |
| `orchestral-battle` | battle | battle, intense | low string ostinato, horns, drums, no big drop |
| `desperate-skirmish` | battle | battle, intense | close percussion, short string figures, tight |
| `imperial-procession` | grand | energetic, upbeat | brass, drums, a wide theme, triumphant |
| `demon-army` | grand | energetic, upbeat | low brass, war drums, a heavy march |
| `fallen-rose` | sad | sad, sorrow | solo cello, slow, a small room |
| `mourning-strings` | sad | sad, sorrow | low strings, a long line, no percussion |
| `rose-garden-dream` | romantic | romantic | harp, warm strings, a slow waltz, tender |
| `ballroom-waltz` | romantic | romantic | small orchestra, a waltz, light and formal |
| `gamer-panic` | playful | playful, light | pizzicato, woodwinds, a comic run, light |
| `comic-court` | playful | playful, light | bassoon, plucked strings, a dry comic step |
| `ambush` | tense | tense, uneasy | low drone, a ticking pulse, dissonant strings |
| `hidden-enemy` | tense | tense, uneasy | high sustained strings, a slow irregular pulse |
| `vampire-waltz` | gothic | gothic, elegant, dark | harpsichord, low strings, a dark waltz, no horror stings |
| `crimson-throne` | gothic | gothic, elegant, dark | organ, low brass, a slow processional, cold |
| `court-ceremony` | royal | royal, court, ceremonial, palace | stately brass, strings, timpani, formal |
| `crown-hall` | royal | royal, court, ceremonial, palace | a small court orchestra, a slow pavane, restrained |
| `cathedral-light` | sacred | sacred, holy, cathedral, reverent | organ, bells, sustained strings, no choir |
| `divine-myth` | sacred | sacred, holy, cathedral, reverent | low organ, high strings, a wide slow theme |
| `whispered-plan` | intrigue | intrigue, scheming, conspiracy | pizzicato, harp harmonics, a low string bed |
| `demon-council` | intrigue | intrigue, scheming, conspiracy | low strings, a slow plucked figure, a coiled pulse |
| `setting-sail` | adventure | adventure, sea, journey, swashbuckling | strings, flute, hand percussion, a sea lilt |
| `new-horizon` | adventure | adventure, sea, journey, swashbuckling | horns, strings, a forward rhythm, open |

Every prompt ends with the shared suffix from the top of this file. Normalize
with `tools/add-music.sh` and register the track in the score pack's
`music-pool.json`.

### Mix settings

Start here, then tune after the first chapter:

```json
"layers": {
  "effect": {
    "max_coverage": 0.30,
    "cooldown_s": 50.0,
    "min_span_s": 20.0,
    "max_window_s": 70.0,
    "fade_s": 0.3,
    "end_fade_s": 3.0,
    "trim": 0.45
  },
  "music": {
    "level": 0.14,
    "pause_level": 0.18,
    "fade_s": 3.0,
    "xfade_s": 2.0,
    "ramp_s": 0.6
  },
  "inject": {
    "level": 1.0,
    "fade_s": 0.3,
    "stop_fade_s": 3.0,
    "default_hold_s": 2.0,
    "tail_fade_s": 1.0,
    "loop_xfade_s": 0.25
  }
},
"pause": {
  "pause_s": 2.0,
  "max_per_chapter": 1,
  "require_narration": true
},
"duck": {
  "threshold": 0.018,
  "ratio": 7.0,
  "attack": 20,
  "release": 400,
  "head_key": 0.0
}
```

### Music aliases

```json
"music": {
  "vampire": "gothic",
  "dark-elegant": "gothic",
  "courtly": "royal",
  "kingdom": "royal",
  "holy": "sacred",
  "divine": "sacred",
  "scheming": "intrigue",
  "conspiracy": "intrigue",
  "sea": "adventure",
  "journey": "adventure",
  "swashbuckling": "adventure"
}
```

## Workspace-only additions

A pack is general. This book's own words and sounds live in the workspace copy
of `assets/`, never in a pack.

### Book labels

These labels name this book's places. After `workspace new`, add them to the
top of `workspaces/<name>/assets/scene-map.json`. That file is the root of the
tree, so its rules are seen first and win where they match. The packs cover the
general words; this table does not repeat every one. Order specific before
general. An empty effect list is valid; it only sets the reverb.

| match | effect tags | level | reverb |
| --- | --- | --- | --- |
| demon throne, crimson throne, demon audience, demon hall, demon castle hall, demon council, vampire hall, vampire castle hall, throne room, round table | throne, hall | 0.14 | gothic-hall |
| demon courtyard, demon castle yard, demon castle courtyard, vampire courtyard, vampire castle courtyard | castle, courtyard | 0.12 | stone-city |
| vampire manor, vampire estate, vampire duchy, vampire library, vampire castle library, demon library, demon castle library | manor | 0.10 | velvet-room |
| rose garden, blood moon, night garden, vampire garden, vampire castle garden, demon garden, demon castle garden | garden, night | 0.12 | garden-night |
| demon banquet, vampire banquet, crimson feast, demon castle banquet, demon castle feast, vampire castle banquet, vampire castle feast, vampire council, vampire castle council | throne, hall | 0.14 | gothic-hall |
| demon castle, demon fortress, demon palace, vampire castle | castle, corridor | 0.12 | stone-corridor |
| demon city, demon capital, demon district, vampire city | demon-city | 0.14 | stone-city |
| imperial throne, royal throne, cardia throne, amitia throne | audience, hall | 0.14 | marble-hall |
| imperial council, royal council, war council | war-room | 0.12 | war-room |
| amitia castle corridor, cardia castle corridor, imperial castle corridor, royal castle corridor, palace long gallery | corridor | 0.10 | marble-corridor |
| royal banquet, palace banquet, royal feast | banquet | 0.16 | banquet-hall |
| royal garden, palace garden | garden | 0.12 | garden-day |
| palace pool, royal pool | — | 0.0 | courtyard |
| beast altar | shrine, totem | 0.14 | shrine |
| holy hall | cathedral, nave | 0.16 | cathedral |
| free city, aura, adventurer town | market, crowd | 0.14 | market |
| demon god seal, sealed god | crypt | 0.16 | crypt |
| world creation, creation myth | celestial | 0.18 | celestial |
| sanctified, holy mother | cathedral, nave | 0.16 | cathedral |
| palace library, royal archive | — | 0.0 | room |

### Optional title flavor

Two injects for this book's workspace, if you want them. They are book-only, so
they do not go in a general pack:

| key | tags | mode | level | dur | shot |
| --- | --- | --- | --- | --- | --- |
| `rose-petals` | rose, petals, wind, romantic, dream | overlap | 0.3 | 2.0 s | a soft wind through petals — tender, brief, a memory |
| `dream-chime` | dream, chime, ethereal, magic | hit | 0.4 | 2.0 s | one small chime, a long soft tail — distant, gentle, a dream |

## Build order

1. `isekai` and `common`. Add `weapons` and `arcane` once their packs are
   unpacked. The `isekai` pack already has the 10 base moods and the five new
   moods (`gothic`, `royal`, `intrigue`, `adventure`, `sacred`); all 28 tracks
   are pending. No new palette value is needed.
2. `dark-fantasy` and `royal-court`. Add them to the workspace's
   `assets/pack.json`, then run `asset resolve`. The preset's `pack_deps` stays
   the standard four. The `royal` and `intrigue` moods are already in the
   `isekai` palette. This covers Vol 1–2.
3. `beastkin` for Vol 3. It uses the existing moods; no new palette value.
4. `dungeon` for Vol 4. It uses `tense` and `intrigue`; no new palette value.
5. `high-seas` and `sacred` for Vol 6. The `adventure` and `sacred` moods are
   already in the `isekai` palette; no new value.

A texture joins the workspace's `pack.json` only after it passes the gate. The
preset stays the standard four. The workspace is composed when it is created,
so create it after every root exists. A missing root fails the composition and
names the missing pack.

## Commands

> Asset resolve, profile tooling and the pack scripts are removed with the
> legacy `bm-inductor` crates. The commands below stay as reference only;
> `bm` owns workspace creation and the pipeline (`bm --root . create <name> --config <file>`,
> `bm run <name>`).

```sh
# Register a bed or an inject
tools/add-sound.py --apply dark-fantasy place gothic-throne-hall take1.wav take2.wav \
  --tags throne,hall,gothic,stone,vast,dark,court
tools/add-sound.py --apply dark-fantasy moment bat-swarm take1.wav \
  --tags bats,swarm,wings,flight,night --mode overlap --gain 0.5
tools/add-sound.py --apply dark-fantasy moment blood-drip take1.wav \
  --tags blood,drip,liquid,wet,slow --mode trail --hold 2.0 --gain 0.4

# Register a track (create music/ first)
tools/add-music.sh --pool assets/_extends/isekai/music-pool.json \
  --dest assets/_extends/isekai/music \
  --tags gothic,elegant,dark --sound vampire-waltz --as vampire-waltz-1 track.wav

# Fold the packs into the live tree
./backend/target/debug/bm-inductor --root . asset resolve
# If the binary is not built:
# cargo run --manifest-path backend/Cargo.toml -p bm-inductor -- --root . asset resolve

# Gate every pack
cargo test --manifest-path backend/Cargo.toml -p bm-core --test pack_gates -- --nocapture

# Cut and publish a dependency pack
tools/profile.sh pack dark-fantasy --dep
tools/preset-publish.sh sounds dark-fantasy 2026-12-15 profiles/pack/dark-fantasy.tar.zst

# Cut and publish the score pack
tools/profile.sh pack isekai --dep
tools/preset-publish.sh sounds isekai 2026-12-15 profiles/pack/isekai.tar.zst
```

`--gain` is the table's `level`; `--hold` is the solo seconds before a `trail`
tail. `dur` is the clip length, not the hold. `--dep` releases
`assets/_extends/<name>`; without it, `profile.sh` packs the live
`assets/` tree.

## Using the packs

Add the profile preset in `profiles/presets.json`:

```json
"fantasy-isekai": {
  "label": "Fantasy isekai (en) — isekai score, English prompts, PocketTTS",
  "pack": "isekai",
  "pack_deps": [
    "common",
    "isekai",
    "weapons",
    "arcane"
  ],
  "adapter": "fantasy-isekai-en-US",
  "engine": "pocket",
  "crawler": { "type": "known", "file": "re-library.com" }
}
```

The preset is general too, so any English fantasy-isekai book can start from
it. The four deps are the standard base: `common`, the `isekai` score,
`weapons` and `arcane`. The six texture packs are **not** in the preset; the
workspace adds them to its own `assets/pack.json` and resolves them. The
prompts are written in `docs/adapters/fantasy-isekai.md`; the preset uses
`fantasy-isekai-en-US`.

The old `bm-inductor workspace new ... --profile fantasy-isekai` command is
removed; create the workspace with `bm --root . create <name> --config <file>` and add the
deps as shown below.

```sh
python3 - <<'PY'
import json
p = 'workspaces/vampire-princess-rose-colored-dream/assets/pack.json'
d = json.load(open(p))
d['deps'] += ['dark-fantasy', 'royal-court', 'beastkin', 'dungeon', 'high-seas', 'sacred']
json.dump(d, open(p, 'w'), indent=2)
PY
./backend/target/debug/bm-inductor --root . asset resolve
```

The book's name appears here only, as the workspace folder. No pack and no
preset carries it. The workspace's own `assets/scene-map.json` holds the book
labels; the texture packs stay general.

The crawler is the one site-specific line: this book is on `re-library.com`,
and `crawl.params.entry` in `crawlers/knownsites.json` names its index page.
Another site changes `file`; another book on the same site changes `entry`.

Every root in `pack_deps` must be unpacked first, and the preset entry must
exist. If the command fails, remove `workspaces/<name>/` before you retry: the
new workspace is already on disk, and a second run stops with "workspace
already exists".

`pack` names the composed pack `isekai`; `pack_deps` is the standard base,
weakest first. The workspace's own `pack.json` adds the textures; `asset
resolve` fills them in. The name is a label for the workspace's own
composition, not the released `isekai` pack. Swap `arcane` for `magic` if you
keep `magic`, and never name both.

## Open decisions

- Whether `rose-petals` and `dream-chime` are worth the extra work. They are
  book-only injects, not part of a general pack.
- Voice packs are yours; this file does not choose any.
