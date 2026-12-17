# normalize-audio.sh — bring clips to the house spec

```bash
I_TARGET=-26 TP_TARGET=-3 tools/normalize-audio.sh <src-dir> <dest-dir>   # places (beds, under the voice)
I_TARGET=-20 TP_TARGET=-3 tools/normalize-audio.sh <src-dir> <dest-dir>   # moments (hits, in front)
```

What it does to every clip: trim leading/trailing silence, short fades at both
edges (click guard), two-pass loudnorm to the target (linear gain — dynamics
survive), mono 48 kHz 64k mp3, all metadata dropped. The trim is capped at
`TRIM_FLOOR` (-45 dB) for normal-level sources, but a quiet clip is trimmed
relatively (`TRIM_REL` 40 dB below its peak, clamped to `TRIM_MIN` -70 dB) so a
soft tail is not cut off. Clips under `PEAK_UNDER` (default 0.5 s) are
peak-placed instead of loudness-measured: they are set 0.5 dB under `TP_TARGET`
so mp3 ringing still lands at or under the -3 dBTP ceiling. A clip that misses
the loudness target or the decoded true-peak ceiling after the linear and
dynamic passes gets a gain and a look-ahead limiter, then is re-measured until
it lands within 0.25 LU and its decoded true peak is at or under `TP_TARGET`;
when mp3 ringing overshoots, the limiter ceiling is lowered by the overshoot
and the pass repeats.

Files already in `<dest-dir>` are left alone — it is how a clip gets in, not a
re-encode pass. Needs `ffmpeg` on PATH.
