use super::tags::normalise_tags;
use crate::util::squeeze_ws;
use serde_json::{json, Value};

/// Surface forms that may NEVER join the bible: pronouns, bare role nouns,
/// proper-name token ("Lý cô nương", "Dịch sư phụ", "lão Ngô", "nữ tử áo
/// trắng") stay: the name does the identifying.
const ALIAS_STOP: [&str; 93] = [
    "hắn",
    "nàng",
    "ta",
    "ngươi",
    "y",
    "huynh",
    "đệ",
    "tỷ",
    "muội",
    "phàm nhân",
    "con",
    "người",
    "tên",
    "tiểu",
    "lão",
    "tiểu tử",
    "narrator",
    "người dẫn chuyện",
    // Bare person nouns: any chapter's unnamed figure matches them.
    "nữ tử",
    "nam tử",
    "cô gái",
    "thiếu nữ",
    "thiếu niên",
    "nam hài",
    "cháu gái",
    "tiểu thư",
    "công tử",
    "tiểu nam hài",
    "nữ nhân này",
    // Titles and offices: every sect has one, and offices change hands.
    "tiền bối",
    "sư phụ",
    "sư thúc",
    "sư tôn",
    "tông chủ",
    "hội trưởng",
    "thánh nữ",
    "phu nhân",
    "lão gia",
    "các hạ",
    "đại vương",
    "vương",
    "tiên nữ",
    // Roles and relations: generic by definition.
    "thuộc hạ",
    "quản gia",
    "lão ca",
    "lão già",
    "lão giả",
    "lão đầu",
    // Kinship and address: who the word points at is decided by who is
    "đồ nhi",
    "đệ tử",
    "sư điệt",
    "ca ca",
    "đại ca",
    "hiền đệ",
    "hiền huynh",
    "lão hữu",
    // Self-references: first-person pronouns wearing a noun's clothes.
    "bản tôn",
    "bổn hoàng",
    // Anaphora and indefinites: "that one", "a mortal".
    "vị kia",
    "ông ta",
    "một thanh niên",
    "một phàm nhân",
    "phàm nhân này",
    "bọn họ",
    "thiếu niên này",
    "vị thiếu niên này",
    "hai vị cô nương",
    "hai cô gái",
    // Species nouns used as names: any second dog/crow/centipede hijacks them.
    "chó",
    "tiểu cẩu",
    "chú chó",
    "con chó",
    "cẩu nhi",
    "quạ đen",
    "con rết",
    // English bare titles and address terms: "Princess" names whoever holds
    // the role, not a person.
    "princess",
    "prince",
    "king",
    "queen",
    "duke",
    "duchess",
    "lord",
    "lady",
    "master",
    "mistress",
    "miss",
    "sir",
    "madam",
    "your highness",
    "your majesty",
    "your grace",
    "young master",
    "young miss",
];

/// Vietnamese letters carrying a diacritic — the tell-tale of un-translated text.
pub(crate) const VI_DIACRITICS: &str =
    "àáạảãâầấậẩẫăằắặẳẵèéẹẻẽêềếệểễìíịỉĩòóọỏõôồốộổỗơờớợởỡùúụủũưừứựửữỳýỵỷỹđ";

/// Honorific/title suffixes that never denote a different person: "Huyền Vũ
/// lão tổ" is Huyền Vũ addressed with respect, not a debut. Stripped (after
const TITLE_SUFFIXES: [&str; 13] = [
    "lão tổ",
    "tiền bối",
    "đại nhân",
    "công tử",
    "tiểu thư",
    "thiếu gia",
    "trưởng lão",
    "sư phụ",
    "sư huynh",
    "sư tỷ",
    "sư đệ",
    "sư muội",
    "đạo hữu",
];

/// Comparison key for character names: squeezed whitespace, no trailing
pub fn canon_key(name: &str) -> String {
    let mut s = squeeze_ws(name);
    if let Some(open) = s.rfind('(') {
        if s.ends_with(')') {
            s = s[..open].trim_end().to_string();
        }
    }
    let mut low = s.to_lowercase();
    loop {
        let mut stripped = false;
        for t in TITLE_SUFFIXES {
            if let Some(rest) = low.strip_suffix(t) {
                let rest = rest.trim_end();
                if !rest.is_empty() {
                    low = rest.to_string();
                    stripped = true;
                    break;
                }
            }
        }
        if !stripped {
            break;
        }
    }
    low.trim().to_string()
}

/// Canonical bible name for any surface form: exact name, then exact alias,
pub fn resolve_speaker(bible: &Value, name: &str) -> String {
    let chars: &[Value] = bible
        .get("characters")
        .and_then(|c| c.as_array())
        .map(|v| v.as_slice())
        .unwrap_or(&[]);
    fn name_of(c: &Value) -> &str {
        c.get("name").and_then(|n| n.as_str()).unwrap_or("")
    }
    let owns = |c: &Value, form: &str| -> bool {
        c.get("proper_aliases")
            .and_then(|a| a.as_array())
            .map(|a| a.iter().any(|x| x.as_str() == Some(form)))
            .unwrap_or(false)
    };
    let owns_key = |c: &Value, key: &str| -> bool {
        c.get("proper_aliases")
            .and_then(|a| a.as_array())
            .map(|a| {
                a.iter()
                    .any(|x| x.as_str().map(canon_key).as_deref() == Some(key))
            })
            .unwrap_or(false)
    };
    // 1. exact name — an identity, never another character's alias.
    for c in chars {
        if name_of(c) == name {
            return name.to_string();
        }
    }
    // 2. exact alias.
    for c in chars {
        if owns(c, name) {
            return name_of(c).to_string();
        }
    }
    let key = canon_key(name);
    // 3. the same name up to case, a title suffix or a trailing description.
    for c in chars {
        if canon_key(name_of(c)) == key {
            return name_of(c).to_string();
        }
    }
    // 4. an alias up to the same folding.
    for c in chars {
        if owns_key(c, &key) {
            return name_of(c).to_string();
        }
    }
    name.to_string()
}

/// The bible entry a surface name belongs to: exact name or alias, the same
/// after case/title folding, then after diacritic folding. `None` when
/// nothing matches, so the caller keeps the spelling it was given.
pub fn resolve_entry(bible: &Value, name: &str) -> Option<String> {
    let key = crate::util::fold(&resolve_speaker(bible, name));
    bible
        .get("characters")
        .and_then(|c| c.as_array())
        .into_iter()
        .flatten()
        .find_map(|c| {
            let n = c.get("name").and_then(|x| x.as_str())?;
            let owns = c
                .get("proper_aliases")
                .and_then(|a| a.as_array())
                .into_iter()
                .flatten()
                .filter_map(|x| x.as_str())
                .any(|x| crate::util::fold(x) == key);
            (crate::util::fold(n) == key || owns).then(|| n.to_string())
        })
}

/// Rewrite a digest's roster + segment speakers to canonical bible names, in
pub fn canonicalize_script(data: &mut Value, bible: &Value) -> usize {
    let mut changed = 0;
    if let Some(roster) = data.get_mut("roster").and_then(|r| r.as_array_mut()) {
        for r in roster.iter_mut() {
            if let Some(n) = r.as_str() {
                let c = resolve_speaker(bible, n);
                if c != n {
                    *r = Value::String(c);
                    changed += 1;
                }
            }
        }
    }
    if let Some(segs) = data.get_mut("segments").and_then(|s| s.as_array_mut()) {
        for s in segs.iter_mut() {
            if let Some(sp) = s.get("speaker").and_then(|v| v.as_str()).map(String::from) {
                let c = resolve_speaker(bible, &sp);
                if c != sp {
                    s["speaker"] = Value::String(c);
                    changed += 1;
                }
            }
        }
    }
    changed
}

fn alias_owner(form: &str, owner: &str, bible: &Value) -> Option<String> {
    // Compared through the canonical key: "Sở Cuồng sư" is owned by whoever
    let (fk, ok) = (canon_key(form), canon_key(owner));
    bible
        .get("characters")
        .and_then(|c| c.as_array())
        .and_then(|chars| {
            chars.iter().find_map(|c| {
                let name = c.get("name").and_then(|n| n.as_str()).unwrap_or("");
                let owns = c
                    .get("proper_aliases")
                    .and_then(|a| a.as_array())
                    .map(|a| {
                        a.iter()
                            .any(|x| x.as_str().map(canon_key) == Some(fk.clone()))
                    })
                    .unwrap_or(false);
                if canon_key(name) != ok && owns {
                    Some(name.to_string())
                } else {
                    None
                }
            })
        })
}

/// Whether a surface form's owner depends on the local scene rather than the
pub(crate) fn is_scenario_dependent(form: &str) -> bool {
    let low = form.trim().to_lowercase();
    // A bare title ("lão tổ", "trưởng lão") is an office, not a name: every
    // sect has one and impersonations wear them, so the chapter decides who it
    // addresses. A surname-decorated form ("Trần công tử") stays claimable.
    ALIAS_STOP.contains(&low.as_str()) || TITLE_SUFFIXES.contains(&low.as_str())
}

/// Heads of descriptions that point at a figure by garb, body or age. They are
/// scene-local even when a bible alias happens to list the form: "người áo
/// đen" in this chapter need not be the character that alias names elsewhere.
const DESCRIPTIVE_HEADS: [&str; 17] = [
    "người",
    "kẻ",
    "tên",
    "gã",
    "nữ tử",
    "nam tử",
    "cô gái",
    "thiếu nữ",
    "thiếu niên",
    "lão giả",
    "lão nhân",
    "lão đầu",
    "thanh niên",
    "nam nhân",
    "nữ nhân",
    "hán tử",
    "đại hán",
];

/// A description, not a name: "người áo đen", "nữ tử áo trắng", "lão giả gầy
/// gò". Bare heads are already in `ALIAS_STOP`; this catches the decorated
/// forms.
pub(crate) fn is_descriptive_epithet(form: &str) -> bool {
    let low = form.trim().to_lowercase();
    low.split_whitespace().count() >= 3
        && DESCRIPTIVE_HEADS.iter().any(|&head| {
            low.strip_prefix(head)
                .is_some_and(|rest| rest.starts_with(' '))
        })
}

/// Whether the chapter itself names this character: its canonical name or a
/// name-bearing alias occurs in the source. Pronouns and descriptions do not
/// name anyone, however many bible aliases list them.
pub(crate) fn named_in_source(
    source: &str,
    owner: &str,
    bible: &Value,
    mentions: &serde_json::Map<String, Value>,
) -> bool {
    let source = source.to_lowercase();
    let has = |form: &str| {
        let form = form.trim().to_lowercase();
        !form.is_empty() && source.contains(form.as_str())
    };
    if has(owner) {
        return true;
    }
    let name_bearing = |form: &str| !is_scenario_dependent(form) && !is_descriptive_epithet(form);
    let aliases = bible
        .get("characters")
        .and_then(|c| c.as_array())
        .into_iter()
        .flatten()
        .find(|c| c.get("name").and_then(|n| n.as_str()) == Some(owner))
        .and_then(|c| c.get("proper_aliases"))
        .and_then(|a| a.as_array());
    if aliases
        .into_iter()
        .flatten()
        .filter_map(|a| a.as_str())
        .any(|a| a != owner && name_bearing(a) && has(a))
    {
        return true;
    }
    mentions
        .iter()
        .any(|(form, o)| o.as_str() == Some(owner) && name_bearing(form) && has(form))
}

/// Whether a descriptive alias of this character occurs in the source. Used
/// when the model obeys rule 1 and leaves the description out of `mentions`:
/// the roster entry still has no name-bearing support in the chapter.
pub(crate) fn describes_in_source(source: &str, owner: &str, bible: &Value) -> bool {
    let source = source.to_lowercase();
    let aliases = bible
        .get("characters")
        .and_then(|c| c.as_array())
        .into_iter()
        .flatten()
        .find(|c| c.get("name").and_then(|n| n.as_str()) == Some(owner))
        .and_then(|c| c.get("proper_aliases"))
        .and_then(|a| a.as_array());
    aliases
        .into_iter()
        .flatten()
        .filter_map(|a| a.as_str())
        .any(|a| is_descriptive_epithet(a) && source.contains(&a.trim().to_lowercase()))
}

/// Proper-name forms may join the bible; pronouns/generics stay chapter-local.
fn promotable(form: &str, owner: &str, bible: &Value, log: &mut Vec<String>) -> Option<String> {
    let f = form.trim();
    if f.is_empty() || is_scenario_dependent(f) || f.chars().count() < 2 {
        return None;
    }
    if let Some(conflict) = alias_owner(f, owner, bible) {
        log.push(format!(
            "   bible: reject alias {f:?} for {owner} (owned by {conflict})"
        ));
        return None;
    }
    Some(f.to_string())
}

/// Attach surface forms to an existing character's `proper_aliases`, through
fn attach_aliases(
    bible: &mut Value,
    owner: &str,
    forms: &[String],
    chapter: &str,
    log: &mut Vec<String>,
) {
    let mut ok_forms: Vec<String> = Vec::new();
    for f in forms {
        if let Some(ok) = promotable(f, owner, bible, log) {
            if !ok_forms.contains(&ok) {
                ok_forms.push(ok);
            }
        }
    }
    if ok_forms.is_empty() {
        return;
    }
    if let Some(arr) = bible.get_mut("characters").and_then(|c| c.as_array_mut()) {
        for c in arr.iter_mut() {
            if c.get("name").and_then(|n| n.as_str()) == Some(owner) {
                let aliases = c.get_mut("proper_aliases").and_then(|a| a.as_array_mut());
                if let Some(aliases) = aliases {
                    for ok in &ok_forms {
                        if !aliases.iter().any(|x| x.as_str() == Some(ok.as_str())) {
                            aliases.push(json!(ok));
                            log.push(format!("   bible alias {ok:?} -> {owner} [{chapter}]"));
                        }
                    }
                }
            }
        }
    }
}

/// Drop the stop-listed forms from one character's alias list, keeping the
fn strip_stopped_aliases(name: &str, aliases: &mut Vec<String>) {
    let name_low = name.trim().to_lowercase();
    aliases.retain(|a| {
        let low = a.trim().to_lowercase();
        low == name_low || !is_scenario_dependent(&low)
    });
}

/// Drop ambiguous surface forms from every character's `proper_aliases`.
pub fn scrub_ambiguous_aliases(bible: &mut Value) -> Vec<String> {
    let mut log = Vec::new();
    let Some(chars) = bible.get_mut("characters").and_then(|c| c.as_array_mut()) else {
        return log;
    };
    for c in chars.iter_mut() {
        let name = c
            .get("name")
            .and_then(|n| n.as_str())
            .unwrap_or("")
            .to_string();
        let Some(aliases) = c.get_mut("proper_aliases").and_then(|a| a.as_array_mut()) else {
            continue;
        };
        let mut forms: Vec<String> = aliases
            .iter()
            .filter_map(|a| a.as_str().map(String::from))
            .collect();
        let before = forms.len();
        strip_stopped_aliases(&name, &mut forms);
        if forms.len() == before {
            continue;
        }
        let kept = forms.clone();
        aliases.clear();
        for f in forms {
            aliases.push(json!(f));
        }
        log.push(format!(
            "   bible scrub {name:?}: dropped {} ambiguous alias(es), kept {kept:?}",
            before - kept.len()
        ));
    }
    log
}

/// Fold a digest's new-character/alias findings into the shared bible.
pub fn merge_bible(bible: &mut Value, data: &Value, chapter: &str) -> Vec<String> {
    let mut log = Vec::new();

    // Heal before writing. A bible polluted by an older merge keeps a bare
    log.extend(scrub_ambiguous_aliases(bible));

    let new_chars = data
        .get("new_characters")
        .and_then(|c| c.as_array())
        .cloned()
        .unwrap_or_default();

    for nc in &new_chars {
        let name = nc
            .get("name")
            .and_then(|n| n.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if name.is_empty() {
            continue;
        }
        let extra: Vec<String> = nc
            .get("proper_aliases")
            .and_then(|a| a.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        // A variant spelling of someone already in the bible folds into them —
        let key = canon_key(&name);
        let matched = bible
            .get("characters")
            .and_then(|c| c.as_array())
            .and_then(|a| {
                a.iter().find_map(|c| {
                    let n = c.get("name").and_then(|x| x.as_str()).unwrap_or("");
                    (canon_key(n) == key).then(|| n.to_string())
                })
            });
        if let Some(owner) = matched {
            let mut forms = vec![name.clone()];
            forms.extend(extra);
            attach_aliases(bible, &owner, &forms, chapter, &mut log);
            log.push(format!("   bible =fold {name:?} into {owner} [{chapter}]"));
            continue;
        }
        // The name itself always joins (ownership veto only): a character must be
        let mut aliases: Vec<String> = Vec::new();
        if let Some(conflict) = alias_owner(&name, &name, bible) {
            log.push(format!(
                "   bible: reject name {name:?} (owned by {conflict})"
            ));
        } else {
            aliases.push(name.clone());
        }
        if let Some(extra) = nc.get("proper_aliases").and_then(|a| a.as_array()) {
            for x in extra.iter().filter_map(|x| x.as_str()) {
                if let Some(ok) = promotable(x, &name, bible, &mut log) {
                    if !aliases.contains(&ok) {
                        aliases.push(ok);
                    }
                }
            }
        }
        let hint = nc
            .get("voice_hint")
            .and_then(|h| h.as_str())
            .unwrap_or("")
            .to_string();
        let entry = json!({
            "name": name,
            "personality": nc.get("personality").cloned().unwrap_or(json!("")),
            "voice_hint": hint,
            "tags": normalise_tags(nc.get("tags")),
            "proper_aliases": aliases,
            "first_seen": chapter,
            "chapters_seen": [],
        });
        log.push(format!("   bible +{name} ({hint}) [{chapter}]"));
        if let Some(arr) = bible.get_mut("characters").and_then(|c| c.as_array_mut()) {
            arr.push(entry);
        }
    }

    if let Some(map) = data.get("new_aliases").and_then(|a| a.as_object()) {
        for (raw_owner, forms) in map {
            // The owner key goes through the same resolution as speakers: a
            let owner = resolve_speaker(bible, raw_owner);
            let owns_character = bible
                .get("characters")
                .and_then(|c| c.as_array())
                .map(|a| {
                    a.iter()
                        .any(|c| c.get("name").and_then(|n| n.as_str()) == Some(owner.as_str()))
                })
                .unwrap_or(false);
            if !owns_character {
                continue;
            }
            let Some(list) = forms.as_array() else {
                continue;
            };
            let strs: Vec<String> = list
                .iter()
                .filter_map(|f| f.as_str().map(String::from))
                .collect();
            attach_aliases(bible, &owner, &strs, chapter, &mut log);
        }
    }

    // Mark everyone who appeared in this chapter.
    let mut spoke: Vec<String> = data
        .get("roster")
        .and_then(|r| r.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    if let Some(segs) = data.get("segments").and_then(|s| s.as_array()) {
        for s in segs {
            if let Some(sp) = s.get("speaker").and_then(|v| v.as_str()) {
                // Canonical comparison: a variant speaker still marks its
                if !spoke.iter().any(|x| canon_key(x) == canon_key(sp)) {
                    spoke.push(sp.to_string());
                }
            }
        }
    }
    if let Some(chars) = bible.get_mut("characters").and_then(|c| c.as_array_mut()) {
        for c in chars.iter_mut() {
            let name = c
                .get("name")
                .and_then(|n| n.as_str())
                .unwrap_or("")
                .to_string();
            if spoke.iter().any(|x| canon_key(x) == canon_key(&name)) {
                let seen = c.get_mut("chapters_seen").and_then(|v| v.as_array_mut());
                if let Some(seen) = seen {
                    if !seen.iter().any(|x| x.as_str() == Some(chapter)) {
                        seen.push(json!(chapter));
                    }
                }
            }
        }
    }

    log
}

// ---------------------------------------------------------------------------

/// One proposed fold: every name in `absorb` is the same person as
pub type BibleMerge = (String, Vec<String>);

/// Fold absorbed entries into their canonical character: aliases and
pub fn apply_merges(bible: &mut Value, merges: &[BibleMerge]) -> (Vec<BibleMerge>, Vec<String>) {
    let mut log = Vec::new();
    let mut applied: Vec<BibleMerge> = Vec::new();
    let Some(chars) = bible.get_mut("characters").and_then(|c| c.as_array_mut()) else {
        return (applied, log);
    };
    for (canonical, absorb) in merges {
        let canon_idx = chars
            .iter()
            .position(|c| c.get("name").and_then(|n| n.as_str()) == Some(canonical.as_str()));
        let Some(ci) = canon_idx else {
            log.push(format!("   reconcile: skip — {canonical:?} not in bible"));
            continue;
        };
        let mut done: Vec<String> = Vec::new();
        for name in absorb {
            if name == canonical {
                continue;
            }
            let Some(ai) = chars
                .iter()
                .position(|c| c.get("name").and_then(|n| n.as_str()) == Some(name.as_str()))
            else {
                continue;
            };
            if ai == ci {
                continue;
            }
            let victim = chars.remove(ai);
            // Removing shifts indices: re-locate the canonical entry.
            let ci = chars
                .iter()
                .position(|c| c.get("name").and_then(|n| n.as_str()) == Some(canonical.as_str()))
                .unwrap_or(usize::MAX);
            if ci == usize::MAX {
                chars.push(victim);
                continue;
            }
            let target = &mut chars[ci];
            let mut aliases: Vec<String> = target
                .get("proper_aliases")
                .and_then(|a| a.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            for a in victim
                .get("proper_aliases")
                .and_then(|x| x.as_array())
                .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)))
                .into_iter()
                .flatten()
                .chain(std::iter::once(name.clone()))
            {
                if !aliases.iter().any(|x| x == &a) {
                    aliases.push(a);
                }
            }
            // A fold must not re-import a generic a scrub just removed.
            strip_stopped_aliases(canonical, &mut aliases);
            target["proper_aliases"] = json!(aliases);
            let mut seen: Vec<String> = target
                .get("chapters_seen")
                .and_then(|a| a.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            for ch in victim
                .get("chapters_seen")
                .and_then(|a| a.as_array())
                .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)))
                .into_iter()
                .flatten()
            {
                if !seen.contains(&ch) {
                    seen.push(ch);
                }
            }
            seen.sort();
            target["chapters_seen"] = json!(seen);
            for key in ["personality", "voice_hint"] {
                let empty = target
                    .get(key)
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().is_empty())
                    .unwrap_or(true);
                if empty {
                    if let Some(v) = victim.get(key).cloned() {
                        target[key] = v;
                    }
                }
            }
            log.push(format!("   reconcile: {name:?} -> {canonical}"));
            done.push(name.clone());
        }
        if !done.is_empty() {
            applied.push((canonical.clone(), done));
        }
    }
    (applied, log)
}

#[cfg(test)]
mod tests;
