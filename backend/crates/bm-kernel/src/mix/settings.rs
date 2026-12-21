use super::*;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Levels {
    pub speech: f64,
    pub bed: f64,
    pub hit: f64,
    pub music: f64,
}

impl Levels {
    pub(crate) fn of(&self, kind: CueKind) -> f64 {
        match kind {
            CueKind::Bed => self.bed,
            CueKind::Hit => self.hit,
            CueKind::Music => self.music,
        }
    }
}

impl Default for Levels {
    fn default() -> Levels {
        Levels {
            speech: 1.0,
            bed: 0.5,
            hit: 1.0,
            music: 0.06,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Before {
    pub bed: f64,
    pub hit: f64,
    pub music: f64,
}

impl Before {
    pub(crate) fn of(&self, kind: CueKind) -> f64 {
        match kind {
            CueKind::Bed => self.bed,
            CueKind::Hit => self.hit,
            CueKind::Music => self.music,
        }
    }
}

impl Default for Before {
    fn default() -> Before {
        Before {
            bed: 1.5,
            hit: 0.0,
            music: 0.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Pauses {
    pub line_gap_s: f64,
    pub before: Before,
    pub max_beats_per_chapter: usize,
}

impl Default for Pauses {
    fn default() -> Pauses {
        Pauses {
            line_gap_s: 0.3,
            before: Before::default(),
            max_beats_per_chapter: 1,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Fades {
    pub voice_s: f64,
    pub bed_in_s: f64,
    pub bed_out_s: f64,
    pub bed_end_s: f64,
    pub music_in_s: f64,
    pub music_out_s: f64,
    pub music_xfade_s: f64,
    pub hit_s: f64,
    pub hit_stop_s: f64,
    pub hit_tail_s: f64,
    pub loop_xfade_s: f64,
    pub oneshot_out_s: f64,
}

impl Default for Fades {
    fn default() -> Fades {
        Fades {
            voice_s: 0.1,
            bed_in_s: 0.3,
            bed_out_s: 0.3,
            bed_end_s: 3.0,
            music_in_s: 3.0,
            music_out_s: 3.0,
            music_xfade_s: 2.0,
            hit_s: 0.3,
            hit_stop_s: 3.0,
            hit_tail_s: 1.0,
            loop_xfade_s: 0.25,
            oneshot_out_s: 0.4,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Duck {
    pub threshold: f64,
    pub ratio: f64,
    pub attack_ms: u32,
    pub release_ms: u32,
    pub head_key: f64,
}

impl Default for Duck {
    fn default() -> Duck {
        Duck {
            threshold: 0.02,
            ratio: 6.0,
            attack_ms: 20,
            release_ms: 400,
            head_key: 0.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Music {
    pub pause_gain: f64,
    pub ramp_s: f64,
}

impl Default for Music {
    fn default() -> Music {
        Music {
            pause_gain: 1.42,
            ramp_s: 0.6,
        }
    }
}

/// The resolved `mix` block: missing or non-number keys fall back to their defaults.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct MixSettings {
    pub levels: Levels,
    pub pauses: Pauses,
    pub speed: f64,
    pub loudness: f64,
    pub peak_db: f64,
    pub fades: Fades,
    pub duck: Duck,
    pub music: Music,
    pub tail_gain: f64,
}

impl Default for MixSettings {
    fn default() -> MixSettings {
        MixSettings {
            levels: Levels::default(),
            pauses: Pauses::default(),
            speed: 1.25,
            loudness: -16.0,
            peak_db: -1.5,
            fades: Fades::default(),
            duck: Duck::default(),
            music: Music::default(),
            tail_gain: 0.1,
        }
    }
}

fn get<'a>(value: &'a Value, path: &[&str]) -> Option<&'a Value> {
    path.iter().try_fold(value, |at, key| at.get(*key))
}

fn num(value: Option<&Value>, default: f64) -> f64 {
    value
        .and_then(Value::as_f64)
        .filter(|n| n.is_finite())
        .unwrap_or(default)
}

fn non_negative(value: Option<&Value>, default: f64) -> f64 {
    num(value, default).max(0.0)
}

fn whole(value: Option<&Value>, default: u64) -> u64 {
    value.and_then(Value::as_u64).unwrap_or(default)
}

impl MixSettings {
    pub(crate) fn from_settings(settings: &Settings) -> MixSettings {
        MixSettings::from_json(settings.get("mix").unwrap_or(&Value::Null))
    }

    pub(crate) fn from_json(value: &Value) -> MixSettings {
        let default = MixSettings::default();
        let n = |path: &[&str], fallback: f64| non_negative(get(value, path), fallback);
        let speed = match value.get("speed").and_then(Value::as_f64) {
            Some(n) if n.is_finite() && n > 0.0 => n,
            _ => default.speed,
        };
        MixSettings {
            levels: Levels {
                speech: n(&["levels", "speech"], default.levels.speech),
                bed: n(&["levels", "bed"], default.levels.bed),
                hit: n(&["levels", "hit"], default.levels.hit),
                music: n(&["levels", "music"], default.levels.music),
            },
            pauses: Pauses {
                line_gap_s: n(&["pauses", "line_gap_s"], default.pauses.line_gap_s),
                before: Before {
                    bed: n(&["pauses", "before", "bed"], default.pauses.before.bed),
                    hit: n(&["pauses", "before", "hit"], default.pauses.before.hit),
                    music: n(&["pauses", "before", "music"], default.pauses.before.music),
                },
                max_beats_per_chapter: usize::try_from(whole(
                    get(value, &["pauses", "max_beats_per_chapter"]),
                    default.pauses.max_beats_per_chapter as u64,
                ))
                .unwrap_or(usize::MAX),
            },
            speed,
            loudness: num(get(value, &["loudness"]), default.loudness),
            peak_db: num(get(value, &["peak_db"]), default.peak_db),
            fades: Fades {
                voice_s: n(&["fades", "voice_s"], default.fades.voice_s),
                bed_in_s: n(&["fades", "bed_in_s"], default.fades.bed_in_s),
                bed_out_s: n(&["fades", "bed_out_s"], default.fades.bed_out_s),
                bed_end_s: n(&["fades", "bed_end_s"], default.fades.bed_end_s),
                music_in_s: n(&["fades", "music_in_s"], default.fades.music_in_s),
                music_out_s: n(&["fades", "music_out_s"], default.fades.music_out_s),
                music_xfade_s: n(&["fades", "music_xfade_s"], default.fades.music_xfade_s),
                hit_s: n(&["fades", "hit_s"], default.fades.hit_s),
                hit_stop_s: n(&["fades", "hit_stop_s"], default.fades.hit_stop_s),
                hit_tail_s: n(&["fades", "hit_tail_s"], default.fades.hit_tail_s),
                loop_xfade_s: n(&["fades", "loop_xfade_s"], default.fades.loop_xfade_s),
                oneshot_out_s: n(&["fades", "oneshot_out_s"], default.fades.oneshot_out_s),
            },
            duck: Duck {
                threshold: num(get(value, &["duck", "threshold"]), default.duck.threshold),
                ratio: num(get(value, &["duck", "ratio"]), default.duck.ratio),
                attack_ms: u32::try_from(whole(
                    get(value, &["duck", "attack_ms"]),
                    default.duck.attack_ms as u64,
                ))
                .unwrap_or(u32::MAX),
                release_ms: u32::try_from(whole(
                    get(value, &["duck", "release_ms"]),
                    default.duck.release_ms as u64,
                ))
                .unwrap_or(u32::MAX),
                head_key: n(&["duck", "head_key"], default.duck.head_key),
            },
            music: Music {
                pause_gain: n(&["music", "pause_gain"], default.music.pause_gain),
                ramp_s: n(&["music", "ramp_s"], default.music.ramp_s),
            },
            tail_gain: n(&["tail_gain"], default.tail_gain),
        }
    }

    pub(crate) fn to_json(&self) -> Value {
        json!({
            "levels": {
                "speech": self.levels.speech,
                "bed": self.levels.bed,
                "hit": self.levels.hit,
                "music": self.levels.music,
            },
            "pauses": {
                "line_gap_s": self.pauses.line_gap_s,
                "before": {
                    "bed": self.pauses.before.bed,
                    "hit": self.pauses.before.hit,
                    "music": self.pauses.before.music,
                },
                "max_beats_per_chapter": self.pauses.max_beats_per_chapter,
            },
            "speed": self.speed,
            "loudness": self.loudness,
            "peak_db": self.peak_db,
            "fades": {
                "voice_s": self.fades.voice_s,
                "bed_in_s": self.fades.bed_in_s,
                "bed_out_s": self.fades.bed_out_s,
                "bed_end_s": self.fades.bed_end_s,
                "music_in_s": self.fades.music_in_s,
                "music_out_s": self.fades.music_out_s,
                "music_xfade_s": self.fades.music_xfade_s,
                "hit_s": self.fades.hit_s,
                "hit_stop_s": self.fades.hit_stop_s,
                "hit_tail_s": self.fades.hit_tail_s,
                "loop_xfade_s": self.fades.loop_xfade_s,
                "oneshot_out_s": self.fades.oneshot_out_s,
            },
            "duck": {
                "threshold": self.duck.threshold,
                "ratio": self.duck.ratio,
                "attack_ms": self.duck.attack_ms,
                "release_ms": self.duck.release_ms,
                "head_key": self.duck.head_key,
            },
            "music": {
                "pause_gain": self.music.pause_gain,
                "ramp_s": self.music.ramp_s,
            },
            "tail_gain": self.tail_gain,
        })
    }
}
