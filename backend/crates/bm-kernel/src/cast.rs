//! Casting: which voice speaks each entity, role and anonymous profile
//! (spec §4, §10, §22).

use std::collections::BTreeMap;

use serde_json::Value;

use crate::contracts::{Cast, CastEntry, Script, Slot};
use crate::engine::{seed, Engine};
use crate::ids::{EntityId, Speaker};

struct Wish {
    tags: Vec<String>,
    avoid: Vec<String>,
}

fn wish(value: &Value) -> Wish {
    Wish {
        tags: string_list(value.get("tags")),
        avoid: string_list(value.get("avoid")),
    }
}

fn string_list(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_owned))
                .collect()
        })
}

fn wishes(input: &Value) -> BTreeMap<String, Wish> {
    let mut out = BTreeMap::new();
    if let Some(map) = input.get("wishes").and_then(Value::as_object) {
        for (key, value) in map {
            out.insert(key.clone(), wish(value));
        }
    }
    out
}

fn hint_wish(bible: &crate::bible::Bible, entity: EntityId) -> Wish {
    let mut tags = Vec::new();
    let mut avoid = Vec::new();
    if let Some(found) = bible.entities.iter().find(|item| item.id == entity) {
        for hint in found.hints.iter().filter(|hint| hint.field == "voice") {
            for tag in &hint.values {
                if !tags.contains(tag) {
                    tags.push(tag.clone());
                }
            }
            for tag in &hint.avoid {
                if !avoid.contains(tag) {
                    avoid.push(tag.clone());
                }
            }
        }
    }
    Wish { tags, avoid }
}

/// How many slots a profile holds.
fn slots_for(casting: &Value, profile: &str) -> u32 {
    let value = casting.pointer("/anonymous/voices_per_profile");
    let number = match value {
        Some(Value::Object(map)) => map.get(profile).and_then(Value::as_u64),
        Some(Value::Number(n)) => n.as_u64(),
        _ => None,
    };
    number.unwrap_or(2).max(1) as u32
}

fn mode(casting: &Value) -> String {
    casting
        .pointer("/anonymous/mode")
        .and_then(Value::as_str)
        .unwrap_or("combo")
        .to_owned()
}

fn roles_of(script: &Script) -> (bool, bool) {
    let mut narrator = false;
    let mut system = false;
    for line in &script.lines {
        match line.speaker {
            Speaker::Narrator => narrator = true,
            Speaker::System => system = true,
            _ => {}
        }
    }
    (narrator, system)
}

/// Builds the new cast from the bible, the current scripts, the old cast and
/// the engine.
pub fn render(
    input: &Value,
    old: &Cast,
    engine: &Engine,
    target: &str,
    profiles: &[String],
    casting: &Value,
    announce_title: bool,
) -> Result<Cast, String> {
    let bible: crate::bible::Bible = serde_json::from_value(
        input
            .get("Bible")
            .cloned()
            .ok_or_else(|| "render.cast has no Bible".to_owned())?,
    )
    .map_err(|e| format!("not a Bible: {e}"))?;
    let scripts_value = input
        .get("Scripts")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut scripts = Vec::new();
    for entry in &scripts_value {
        let script: Script = serde_json::from_value(
            entry
                .get("script")
                .cloned()
                .ok_or_else(|| "a script entry has no script".to_owned())?,
        )
        .map_err(|e| format!("not a Script: {e}"))?;
        scripts.push(script);
    }
    let wished = wishes(input);
    let same_engine = old.engine == engine.name;
    let mut entries: Vec<CastEntry> = if same_engine {
        old.entries.clone()
    } else {
        old.entries
            .iter()
            .filter(|entry| {
                entry.pinned
                    && engine
                        .voice(&entry.voice)
                        .is_some_and(|voice| crate::engine::speaks(voice, target))
            })
            .cloned()
            .collect()
    };
    let mut slots: Vec<Slot> = if same_engine {
        old.slots.clone()
    } else {
        old.slots
            .iter()
            .filter(|slot| engine.voice(&slot.voice).is_some())
            .cloned()
            .collect()
    };
    let mut speakers: Vec<EntityId> = Vec::new();
    let mut narrator = announce_title && !scripts.is_empty();
    let mut system = false;
    let mut seen_profiles: Vec<String> = Vec::new();
    for script in &scripts {
        let (has_narrator, has_system) = roles_of(script);
        narrator |= has_narrator;
        system |= has_system;
        for line in &script.lines {
            if let Speaker::Entity { id } = line.speaker {
                if !speakers.contains(&id) {
                    speakers.push(id);
                }
            }
        }
        for speaker in &script.anonymous {
            if !seen_profiles.contains(&speaker.profile) {
                seen_profiles.push(speaker.profile.clone());
            }
        }
    }
    for profile in &seen_profiles {
        if !profiles.contains(profile) {
            return Err(format!(
                "anonymous profile {profile:?} is not declared by the adapter"
            ));
        }
    }
    let no_voice = |who: &str| -> String {
        if engine.eligible(target).is_empty() {
            format!("no voice speaks {target:?} for {who}")
        } else {
            format!("no voice in the registry fits {who}")
        }
    };
    for id in &speakers {
        if entries.iter().any(|entry| entry.entity == *id) {
            continue;
        }
        let wish = wished
            .get(&id.to_string())
            .map(|w| Wish {
                tags: w.tags.clone(),
                avoid: w.avoid.clone(),
            })
            .unwrap_or_else(|| hint_wish(&bible, *id));
        let voice = engine
            .pick(
                target,
                &wish.tags,
                &wish.avoid,
                seed(&format!("entity:{id}")),
            )
            .ok_or_else(|| no_voice(&id.to_string()))?;
        entries.push(CastEntry {
            entity: *id,
            voice: voice.id.clone(),
            pinned: false,
        });
    }
    if narrator {
        ensure_role(&mut slots, "Narrator", "narrator", &wished, engine, target)?;
    }
    if system {
        ensure_role(&mut slots, "System", "system", &wished, engine, target)?;
    }
    let how = mode(casting);
    if how == "narrator" {
        if !seen_profiles.is_empty() && !slots.iter().any(|slot| slot.profile == "anonymous") {
            let narrator_voice = slots
                .iter()
                .find(|slot| slot.profile == "Narrator")
                .map(|slot| slot.voice.clone());
            let tags = narrator_voice
                .as_deref()
                .and_then(|id| engine.voice(id))
                .map(|voice| voice.tags.clone())
                .unwrap_or_default();
            let mut found: Vec<&crate::engine::Voice> = engine
                .eligible(target)
                .into_iter()
                .filter(|voice| tags.is_empty() || voice.tags.iter().any(|tag| tags.contains(tag)))
                .collect();
            if let Some(narrator) = &narrator_voice {
                found.retain(|voice| &voice.id != narrator);
            }
            if found.is_empty() {
                found = engine
                    .eligible(target)
                    .into_iter()
                    .filter(|voice| {
                        narrator_voice
                            .as_deref()
                            .is_none_or(|narrator| voice.id != narrator)
                    })
                    .collect();
            }
            if found.is_empty() {
                found = engine.eligible(target);
            }
            if found.is_empty() {
                return Err(no_voice("anonymous"));
            }
            let choice = found[(seed("anonymous:narrator") % found.len() as u64) as usize];
            slots.push(Slot {
                profile: "anonymous".to_owned(),
                n: 1,
                voice: choice.id.clone(),
            });
        }
    } else {
        for profile in &seen_profiles {
            let count = slots_for(casting, profile);
            let avoid = wished
                .get(profile)
                .map(|w| w.avoid.clone())
                .unwrap_or_default();
            let fits = engine.fits(target, profile, &avoid);
            if (fits.len() as u32) < count {
                return Err(format!(
                    "anonymous profile {profile:?} needs {count} distinct voices and the registry has {}",
                    fits.len()
                ));
            }
            let existing: Vec<u32> = slots
                .iter()
                .filter(|slot| slot.profile == *profile)
                .map(|slot| slot.n)
                .collect();
            for n in 1..=count {
                if existing.contains(&n) {
                    continue;
                }
                let used: Vec<&str> = slots
                    .iter()
                    .filter(|slot| slot.profile == *profile)
                    .map(|slot| slot.voice.as_str())
                    .collect();
                let free: Vec<&crate::engine::Voice> = fits
                    .iter()
                    .copied()
                    .filter(|voice| !used.contains(&voice.id.as_str()))
                    .collect();
                if free.is_empty() {
                    return Err(format!(
                        "anonymous profile {profile:?} has no unused voice for slot {n}"
                    ));
                }
                let choice =
                    free[(seed(&format!("slot:{profile}:{n}")) % free.len() as u64) as usize];
                slots.push(Slot {
                    profile: profile.clone(),
                    n,
                    voice: choice.id.clone(),
                });
            }
        }
    }
    let changed = old.engine != engine.name || old.entries != entries || old.slots != slots;
    Ok(Cast {
        version: if changed {
            old.version + 1
        } else {
            old.version
        },
        engine: engine.name.clone(),
        entries,
        slots,
    })
}

#[cfg(test)]
mod tests;

fn ensure_role(
    slots: &mut Vec<Slot>,
    role: &str,
    tag: &str,
    wished: &BTreeMap<String, Wish>,
    engine: &Engine,
    target: &str,
) -> Result<(), String> {
    if slots.iter().any(|slot| slot.profile == role && slot.n == 1) {
        return Ok(());
    }
    let wish = wished.get(role);
    let tags = wish.map_or_else(|| vec![tag.to_owned()], |w| w.tags.clone());
    let avoid = wish.map_or_else(Vec::new, |w| w.avoid.clone());
    let voice = engine
        .pick(target, &tags, &avoid, seed(&format!("role:{role}")))
        .ok_or_else(|| format!("no voice speaks {target:?} for {role}"))?;
    slots.push(Slot {
        profile: role.to_owned(),
        n: 1,
        voice: voice.id.clone(),
    });
    Ok(())
}
