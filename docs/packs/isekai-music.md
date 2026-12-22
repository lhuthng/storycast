# isekai music — track sheet

> **Removed pipeline:** the old pack helpers named below (`tools/add-music.sh`,
> `bm-inductor`, `bm-core` pack gates) no longer exist. This sheet is kept as
> reference only.

The 28 score tracks for the `isekai` score pack, one file per key in
`assets/_extends/isekai/music/`. Keys and tags match
`assets/_extends/isekai/music-pool.json`; `done` tracks the work.

## Style

These prompts target the sound of a Japanese fantasy anime score: full
orchestra with a strong, memorable melody, agile strings, bright brass and
horns, piano and harp, folk colours (fiddle, lute, whistle, accordion) for the
town and adventure tracks, woodwinds for the comic tracks, and lively,
well-played percussion where the mood allows. The energy of anime music comes
from real themes and motion, not from a build or a drop. Each prompt keeps the
original track's role (quiet stays sparse, tense stays coiled, battle stays
fast) and adds the anime orchestral colour.

## Recipe

- **Prompt suffix.** Every prompt already ends with:
  `instrumental, no vocals, no lyrics, no vocal humming, no choir, no riser, no trailer drums, no big drop, seamless loop, 2 to 3 minutes`
- **Length.** Generate 3:00 or longer. Crossfade the last 30 s onto the first
  and cut to 150 s:

  ```sh
  ffmpeg -i raw.wav -filter_complex \
    "[0:a]atrim=0:150,asetpts=N/SR/TB[t];[0:a]atrim=150:180,asetpts=N/SR/TB[h];\
     [h][t]acrossfade=d=4:c1=tri:c2=tri" -t 150 loop.wav
  ```

  If the generator caps at 120 s, use a 10 s tail and cut to 110 s (the floor
  of the 110–202 s house range):

  ```sh
  ffmpeg -i raw.wav -filter_complex \
    "[0:a]atrim=0:110,asetpts=N/SR/TB[t];[0:a]atrim=110:120,asetpts=N/SR/TB[h];\
     [h][t]acrossfade=d=4:c1=tri:c2=tri" -t 110 loop.wav
  ```

- **Normalize and register.** The old `tools/add-music.sh` helper is removed
  with the legacy pack tooling. It applied the music house spec (−23 LUFS,
  96k mp3, mono 48 kHz) and added the file to the pool:

  ```sh
  tools/add-music.sh --pool assets/_extends/isekai/music-pool.json \
    --dest assets/_extends/isekai/music \
    --tags gothic,elegant,dark --sound vampire-waltz --as vampire-waltz-1 loop.wav
  ```

  The normalizer leaves an existing destination file alone, so delete
  `assets/_extends/isekai/music/<key>-1.mp3` before adding a new take.

- **Verify.** After all 28 files land, the old flow resolved workspace assets
  and ran the pack gates. Both commands are removed with the legacy crates.

## Tracks

| done | key | mood | tags | file | prompt |
| --- | --- | --- | --- | --- | --- |
| [x] | `candlelit-chamber` | quiet | soft, calm | `music/candlelit-chamber-1.mp3` | Japanese fantasy anime score, quiet night chamber: solo harp arpeggios, soft warm strings, celesta glints, a low room tone, tender slow melody, sparse and intimate, instrumental, no vocals, no lyrics, no vocal humming, no choir, no riser, no trailer drums, no big drop, seamless loop, 2 to 3 minutes |
| [x] | `empty-castle` | quiet | soft, calm | `music/empty-castle-1.mp3` | Japanese fantasy anime score, lonely empty castle: chamber string orchestra with distant low strings, solo piano notes with long reverb, slow air, celesta echoes, cold stone tone, spacious and melancholy, instrumental, no vocals, no lyrics, no vocal humming, no choir, no riser, no trailer drums, no big drop, seamless loop, 2 to 3 minutes |
| [x] | `hearth-manor` | warm | warm, indoor | `music/hearth-manor-1.mp3` | Japanese fantasy anime slice-of-life score: small folk orchestra with warm acoustic guitar and lute, soft string pad, low fireplace crackle, gentle folk melody, unhurried and cosy, instrumental, no vocals, no lyrics, no vocal humming, no choir, no riser, no trailer drums, no big drop, seamless loop, 2 to 3 minutes |
| [x] | `tavern-warm` | warm | warm, indoor | `music/tavern-warm-1.mp3` | Japanese fantasy anime tavern scene: small anime folk orchestra, lively Celtic fiddle and tin whistle, warm low strings, plucked lute, light bodhran hand drum, cheerful folk dance melody, distant tavern murmur, no clear voices, instrumental, no vocals, no lyrics, no vocal humming, no choir, no riser, no trailer drums, no big drop, seamless loop, 2 to 3 minutes |
| [x] | `capital-market` | busy | market, busy | `music/capital-market-1.mp3` | Japanese fantasy anime score, bustling capital market: small chamber orchestra and woodwinds, bright bouncing strings, playful flute melody, clarinet answers, light tambourine and shaker, distant crowd, no clear voices, a forward walking rhythm, cheerful and busy, instrumental, no vocals, no lyrics, no vocal humming, no choir, no riser, no trailer drums, no big drop, seamless loop, 2 to 3 minutes |
| [x] | `port-market` | busy | market, busy | `music/port-market-1.mp3` | Japanese fantasy anime port town score: small anime score ensemble with bright accordion and jig-like strings, tin whistle, acoustic guitar strum, light hand percussion, gulls, working dock bustle, sunny upbeat melody, instrumental, no vocals, no lyrics, no vocal humming, no choir, no riser, no trailer drums, no big drop, seamless loop, 2 to 3 minutes |
| [x] | `orchestral-battle` | battle | battle, intense | `music/orchestral-battle-1.mp3` | Japanese fantasy anime battle score: full orchestra, fast low string ostinato, soaring high strings, heroic horn melody, bright brass, punchy timpani and taiko, driving sword-fight energy, instrumental, no vocals, no lyrics, no vocal humming, no choir, no riser, no trailer drums, no big drop, seamless loop, 2 to 3 minutes |
| [x] | `desperate-skirmish` | battle | battle, intense | `music/desperate-skirmish-1.mp3` | Japanese fantasy anime battle cue: full orchestra with tight snare and taiko percussion, staccato string figures, urgent piano ostinato, sharp brass stabs, fast close push-and-pull, intense and breathless, instrumental, no vocals, no lyrics, no vocal humming, no choir, no riser, no trailer drums, no big drop, seamless loop, 2 to 3 minutes |
| [x] | `imperial-procession` | grand | energetic, upbeat | `music/imperial-procession-1.mp3` | Japanese fantasy anime royal procession: full orchestra, bright brass fanfare, sweeping strings, rolling timpani, sparkling cymbals, proud wide heroic melody at a steady march tempo, triumphant and ceremonious, instrumental, no vocals, no lyrics, no vocal humming, no choir, no riser, no trailer drums, no big drop, seamless loop, 2 to 3 minutes |
| [x] | `demon-army` | grand | energetic, upbeat | `music/demon-army-1.mp3` | Japanese fantasy anime villain army march: full orchestra with low brass and horns, heavy war drums and taiko, dark driving string ostinato, ominous minor-key theme, menacing and grand, instrumental, no vocals, no lyrics, no vocal humming, no choir, no riser, no trailer drums, no big drop, seamless loop, 2 to 3 minutes |
| [x] | `fallen-rose` | sad | sad, sorrow | `music/fallen-rose-1.mp3` | Japanese fantasy anime emotional score: solo cello with piano, slow tender melody, soft string orchestra, small warm room, aching and fragile, instrumental, no vocals, no lyrics, no vocal humming, no choir, no riser, no trailer drums, no big drop, seamless loop, 2 to 3 minutes |
| [x] | `mourning-strings` | sad | sad, sorrow | `music/mourning-strings-1.mp3` | Japanese fantasy anime sorrow cue: chamber string orchestra, low strings, viola melody, slow long swelling line, soft piano, no percussion, mournful and dignified, instrumental, no vocals, no lyrics, no vocal humming, no choir, no riser, no trailer drums, no big drop, seamless loop, 2 to 3 minutes |
| [ ] | `rose-garden-dream` | romantic | romantic | `music/rose-garden-dream-1.mp3` | Japanese fantasy anime romance score: chamber orchestra with harp arpeggios, warm strings, solo piano, a slow tender waltz melody, dreamy and gentle, instrumental, no vocals, no lyrics, no vocal humming, no choir, no riser, no trailer drums, no big drop, seamless loop, 2 to 3 minutes |
| [x] | `ballroom-waltz` | romantic | romantic | `music/ballroom-waltz-1.mp3` | Japanese fantasy anime ballroom scene: small court orchestra, concertmaster solo violin melody, lilting 3/4 waltz, pizzicato bass, sweet woodwinds, light and formal, instrumental, no vocals, no lyrics, no vocal humming, no choir, no riser, no trailer drums, no big drop, seamless loop, 2 to 3 minutes |
| [x] | `gamer-panic` | playful | playful, light | `music/gamer-panic-1.mp3` | Japanese fantasy anime comedy panic cue: small chamber orchestra with fast pizzicato strings, clarinet and bassoon, xylophone, bouncy comic chase rhythm, silly energetic and light-hearted, instrumental, no vocals, no lyrics, no vocal humming, no choir, no riser, no trailer drums, no big drop, seamless loop, 2 to 3 minutes |
| [x] | `comic-court` | playful | playful, light | `music/comic-court-1.mp3` | Japanese fantasy anime comedy court scene: small chamber orchestra with bassoon and staccato plucked strings, woodblock, cheeky clarinet, dry comic step, sly and light, instrumental, no vocals, no lyrics, no vocal humming, no choir, no riser, no trailer drums, no big drop, seamless loop, 2 to 3 minutes |
| [x] | `ambush` | tense | tense, uneasy | `music/ambush-1.mp3` | Japanese fantasy anime suspense cue: chamber string orchestra, low string drone, ticking col legno pulse, dissonant high strings, muted piano figures, gathering danger, brooding and coiled, instrumental, no vocals, no lyrics, no vocal humming, no choir, no riser, no trailer drums, no big drop, seamless loop, 2 to 3 minutes |
| [x] | `hidden-enemy` | tense | tense, uneasy | `music/hidden-enemy-1.mp3` | Japanese fantasy anime intrigue cue: chamber string orchestra, high sustained strings with tremolo, slow irregular low pulse, sparse piano pings, cold dread, suspenseful and watchful, instrumental, no vocals, no lyrics, no vocal humming, no choir, no riser, no trailer drums, no big drop, seamless loop, 2 to 3 minutes |
| [x] | `vampire-waltz` | gothic | gothic, elegant, dark | `music/vampire-waltz-1.mp3` | Japanese fantasy anime gothic waltz: chamber orchestra with harpsichord and plucked strings, low strings, solo violin melody, minor-key 3/4 dark ballroom waltz, elegant and sinister, no horror stings, instrumental, no vocals, no lyrics, no vocal humming, no choir, no riser, no trailer drums, no big drop, seamless loop, 2 to 3 minutes |
| [x] | `crimson-throne` | gothic | gothic, elegant, dark | `music/crimson-throne-1.mp3` | Japanese fantasy anime dark court theme: full orchestra with pipe organ, low brass, slow processional, driving string ostinato, cold majesty, gothic and imposing, instrumental, no vocals, no lyrics, no vocal humming, no choir, no riser, no trailer drums, no big drop, seamless loop, 2 to 3 minutes |
| [x] | `court-ceremony` | royal | royal, court, ceremonial, palace | `music/court-ceremony-1.mp3` | Japanese fantasy anime royal court score: stately brass, full string orchestra, timpani, harp flourishes, formal ceremonial melody, noble and bright, instrumental, no vocals, no lyrics, no vocal humming, no choir, no riser, no trailer drums, no big drop, seamless loop, 2 to 3 minutes |
| [x] | `crown-hall` | royal | royal, court, ceremonial, palace | `music/crown-hall-1.mp3` | Japanese fantasy anime palace score: small court orchestra, slow pavane, solo flute, gentle brass, lute-like plucks, regal and restrained, instrumental, no vocals, no lyrics, no vocal humming, no choir, no riser, no trailer drums, no big drop, seamless loop, 2 to 3 minutes |
| [x] | `cathedral-light` | sacred | sacred, holy, cathedral, reverent | `music/cathedral-light-1.mp3` | Japanese fantasy anime sacred cue: chamber orchestra and pipe organ, bells, sustained high strings, solo violin melody, radiant slow theme, reverent and luminous, instrumental, no vocals, no lyrics, no vocal humming, no choir, no riser, no trailer drums, no big drop, seamless loop, 2 to 3 minutes |
| [x] | `divine-myth` | sacred | sacred, holy, cathedral, reverent | `music/divine-myth-1.mp3` | Japanese fantasy anime divine revelation: full orchestra with low organ, high string tremolo, solo cello theme, harp glissandi, wide slow majestic theme, holy and luminous, instrumental, no vocals, no lyrics, no vocal humming, no choir, no riser, no trailer drums, no big drop, seamless loop, 2 to 3 minutes |
| [x] | `whispered-plan` | intrigue | intrigue, scheming, conspiracy | `music/whispered-plan-1.mp3` | Japanese fantasy anime conspiracy scene: chamber strings, plucked pizzicato strings, harp harmonics, low string bed, faint harpsichord, sneaking melody, sly and quiet, instrumental, no vocals, no lyrics, no vocal humming, no choir, no riser, no trailer drums, no big drop, seamless loop, 2 to 3 minutes |
| [x] | `demon-council` | intrigue | intrigue, scheming, conspiracy | `music/demon-council-1.mp3` | Japanese fantasy anime dark intrigue cue: low string orchestra, slow plucked cello figure, bass clarinet, muted piano, coiled pulse, ominous scheming, instrumental, no vocals, no lyrics, no vocal humming, no choir, no riser, no trailer drums, no big drop, seamless loop, 2 to 3 minutes |
| [x] | `setting-sail` | adventure | adventure, sea, journey, swashbuckling | `music/setting-sail-1.mp3` | Japanese fantasy anime adventure opening: full anime orchestra with sweeping strings, bright flute melody, acoustic guitar strum, fiddle, hand percussion, hopeful sea journey, lively and soaring, instrumental, no vocals, no lyrics, no vocal humming, no choir, no riser, no trailer drums, no big drop, seamless loop, 2 to 3 minutes |
| [x] | `new-horizon` | adventure | adventure, sea, journey, swashbuckling | `music/new-horizon-1.mp3` | Japanese fantasy anime adventure score: full orchestra, heroic horn call, sweeping strings, driving cello ostinato, timpani and hand drums, bright driving tempo, open sunny melody, optimistic forward motion, instrumental, no vocals, no lyrics, no vocal humming, no choir, no riser, no trailer drums, no big drop, seamless loop, 2 to 3 minutes |
