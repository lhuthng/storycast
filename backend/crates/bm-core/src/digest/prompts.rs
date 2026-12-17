use super::attribution::apply_continuity;
use super::attribution::replace_or_miss;
use super::attribution::replace_prompt_section;
use super::attribution::warn_missing_sections;
use super::attribution::Continuity;
use super::attribution::Pass;
use super::sound::sound_rules;
use super::*;
/// Read the scene map, refusing a map that declares no music palette: without
pub(crate) fn load_map(layout: &Layout) -> Result<crate::ambience::SceneMap> {
    let path = layout.assets().join("scene-map.json");
    let map = crate::ambience::load_map(&path)?;
    if map.music_palette.is_empty() {
        anyhow::bail!(
            "{} declares no `music_palette`, so the digest prompt has no \
             vocabulary to offer and no value it emits could be accepted",
            path.display()
        );
    }
    Ok(map)
}

/// The manual context pass: the bible, the chapter, and nothing else.
pub fn build_prompt(layout: &Layout, bible: &Value, chapter_text: &str) -> Result<String> {
    let path = layout.prompt();
    let template = std::fs::read_to_string(&path)
        .with_context(|| format!("reading prompt template {}", path.display()))?;
    Ok(template
        .replace("{bible_json}", &bible_context(bible))
        .replace("{chapter_text}", chapter_text))
}

/// What the context pass found, rendered for the script pass: the cast it must
fn cast_context(context: &Value) -> String {
    let mut lean = serde_json::Map::new();
    lean.insert(
        "roster".into(),
        context.get("roster").cloned().unwrap_or(json!([])),
    );
    lean.insert(
        "mentions".into(),
        context.get("mentions").cloned().unwrap_or(json!({})),
    );
    if let Some(speakers) = context.get("speakers") {
        lean.insert("fixed_speakers".into(), speakers.clone());
    }
    serde_json::to_string_pretty(&Value::Object(lean)).unwrap_or_else(|_| "{}".to_string())
}

/// The script pass's prompt: the bible, the cast the context pass resolved, and
pub fn build_script_prompt(
    layout: &Layout,
    engine: &str,
    bible: &Value,
    context: &Value,
    chapter_text: &str,
) -> Result<String> {
    let path = layout.script_prompt();
    let template = std::fs::read_to_string(&path)
        .with_context(|| format!("reading prompt template {}", path.display()))?;
    let map = load_map(layout)?;
    let palette = crate::ambience::palette_prompt(&map);
    let scene_words = crate::ambience::scene_prompt(&map);
    let pool = crate::audio_pool::load_pool(&layout.assets().join("effect-pool.json"));
    let effects = crate::ambience::effect_tags(&pool).join(", ");
    let injects = crate::ambience::inject_prompt(&crate::audio_pool::load_pool(
        &layout.assets().join("inject-pool.json"),
    ));
    let mut body = template
        .replace("{bible_json}", &bible_context(bible))
        .replace("{cast_json}", &cast_context(context))
        .replace("{music_palette}", &palette)
        .replace("{scene_words}", &scene_words)
        .replace("{effect_tags}", &effects)
        .replace("{inject_sounds}", &injects)
        .replace("{chapter_text}", chapter_text);
    render_nonverbal(&mut body, engine, &mut Vec::new());
    Ok(body)
}

/// Render the bound engine's non-verbal vocabulary into a prompt — or take the
fn render_nonverbal(body: &mut String, engine: &str, missed: &mut Vec<String>) {
    // The declaration API, not a name test: whichever engine is bound answers
    let tags = crate::voices::nonverbals(engine);
    if tags.is_empty() {
        if !strip_section(body, NONVERBAL_RULE, &NONVERBAL_SECTION_ENDS) {
            missed.push("rule 7 (non-verbal)".into());
        }
        // Backstop for a template numbered differently: a placeholder that
        for ph in NONVERBAL_PLACEHOLDERS {
            *body = body.replace(ph, "");
        }
        return;
    }
    *body = body.replace("{voice_tags}", &vocabulary_block(engine, tags));
    for n in tags {
        // The placeholder names are the rule's, but what the answer writes is the
        // *key*: a tag is the engine's spelling and never reaches a segment.
        *body = body.replace(&format!("{{tag_{}}}", n.key), n.key);
    }
}

/// The non-verbal rule's opening heading, which is also how it is found when it
const NONVERBAL_RULE: &str = "7. NON-VERBAL SOUNDS.";
/// The rule after it: the far bound of the sound section, when a template
/// still carries one.
const MUSIC_RULE: &str = "8. MUSIC:";

/// Where the non-verbal rule ends: the input sections that follow the last
/// numbered rule, or the next rule when a template still carries one.
const NONVERBAL_SECTION_ENDS: [&str; 3] = ["\n---BIBLE---", "\nCHAPTER", "\n8. MUSIC:"];

/// Remove a template section from `start_marker` to the earliest of `ends`.
fn strip_section(body: &mut String, start_marker: &str, ends: &[&str]) -> bool {
    let Some(start) = body.find(start_marker) else {
        return false;
    };
    let rest = &body[start..];
    let end = ends
        .iter()
        .filter_map(|e| rest.find(e))
        .min()
        .unwrap_or(rest.len());
    body.replace_range(start..start + end, "");
    true
}

/// Every placeholder the non-verbal rule uses, for the engine that has none.
const NONVERBAL_PLACEHOLDERS: [&str; 4] =
    ["{voice_tags}", "{tag_laugh}", "{tag_sigh}", "{tag_throat}"];

/// The key list the rule renders: the key to name, then what sound it stands for.
/// The answer declares a key — which tag that key renders to is the engine's.
fn vocabulary_block(engine: &str, tags: &[crate::voices::Nonverbal]) -> String {
    let mut out = tags
        .iter()
        .map(|n| format!("  {:<8}{}", n.key, n.gloss))
        .collect::<Vec<_>>()
        .join("\n");
    if let Some(hint) = crate::voices::declaration(engine)
        .map(|d| d.delivery_hint)
        .filter(|hint| !hint.is_empty())
    {
        out.push_str("\n\n");
        out.push_str(hint);
    }
    out
}

/// A deterministic, source-aware view of one chapter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PreparedEvent {
    pub(crate) id: String,
    pub(crate) kind: String,
    pub(crate) text: String,
    pub(crate) at: usize,
    pub(crate) end: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PreparedChapter {
    pub(crate) events: Vec<PreparedEvent>,
    /// The machine-readable form placed in the attribution and staging prompts.
    pub(crate) prompt_json: String,
    /// Where a quote delimiter was still open when the text ran out: a byte
    /// `"` upstream is read start-to-finish in a single voice — the mirror of
    /// the no-quotes case below, and just as silent.
    ///
    /// An offset, not a line number, because the sanitized text is not the file
    /// the operator has open: `sanitize_chapter_text` drops blank lines and
    /// joins paragraphs with a blank one, so a line counted here is not a line
    /// they can go to. [`quote_fault`] turns this into something they can.
    pub(crate) unbalanced_at: Option<usize>,
}

impl PreparedChapter {
    /// How many events are dialogue, as decided by the quote delimiters alone.
    pub(crate) fn dialogue_count(&self) -> usize {
        self.events.iter().filter(|e| e.kind == "dialogue").count()
    }

    /// How many events are thoughts carved out of narration. Counted apart from
    /// dialogue: a thought has no delimiters to check a crawler against, and
    /// counting it as speech would mask the one-voice warning below.
    pub(crate) fn thought_count(&self) -> usize {
        self.events.iter().filter(|e| e.kind == "thought").count()
    }

    /// How many game-system status blocks the preparer assigned to System.
    pub(crate) fn system_count(&self) -> usize {
        self.events.iter().filter(|e| e.kind == "system").count()
    }

    /// One line saying how this chapter was split, and what to check if the
    /// split looks wrong.
    ///
    /// This exists because of a **blind spot, not a bug**. Narration and
    /// dialogue are told apart by quote marks and nothing else, so a chapter
    /// with no quote marks is one long run of narration, and from there
    /// *nothing downstream complains*: every ledger row is green while the
    /// whole book is read in a single voice. The validators can only catch a
    /// model that disagrees with *the text it was given*; they cannot catch
    /// text that never offered a speaker to disagree with.
    ///
    /// Which is why the message is worded as a thing to check and not an
    /// accusation. A genuinely single-voice chapter is a real thing, and
    /// blaming the crawler on every one of them would train the operator to
    /// ignore the line exactly when it matters.
    ///
    /// The mirror case gets the same treatment. Too few quote marks reads as
    /// one voice, and so do *too many*: an unbalanced chapter leaves a
    /// delimiter open and every span after it becomes one dialogue event, so
    /// the count looks healthy while the chapter is one long speech. Neither
    /// shape is visible to the validators, which can only catch a model
    /// disagreeing with the text it was given.
    pub(crate) fn split_summary(&self) -> String {
        let dialogue = self.dialogue_count();
        let thought = self.thought_count();
        let system = self.system_count();
        let narration = self.events.len() - dialogue - thought - system;
        let mut s = format!(
            "   prepared {} event(s): {narration} narration, {dialogue} dialogue, {thought} thought, {system} system",
            self.events.len()
        );
        if self.events.is_empty() {
            s.push_str(" — nothing to attribute; the chapter text is empty");
        } else if dialogue == 0 {
            s.push_str(
                " — no dialogue found, so all of it will be read in one voice. That is correct \
                 if the chapter really is narration. If people are talking in it, the quote \
                 marks are not in the text: check the crawler's container selector, and \
                 whether this site marks speech with something other than \" or “, 「, 『",
            );
        } else if self.unbalanced_at.is_some() {
            s.push_str(
                " — a quote is still open at the end of the chapter, so everything after the \
                 last matched pair was read as one speech. Check the crawler's container \
                 selector: the chapter is probably cut short or lost a closing quote",
            );
        } else if narration == 0 {
            // Every event landed inside quotes. Legal, and true of a chapter
            s.push_str(
                " — no narration at all, so the whole chapter will be read as speech. That is \
                 correct for a chapter that is all dialogue or a system panel. If the prose is \
                 there, the site is marking speech with something this scanner reads as a quote \
                 delimiter",
            );
        }
        s
    }
}

pub(crate) fn prepared_event(
    id: usize,
    kind: &str,
    text: &str,
    at: usize,
    end: usize,
) -> Option<PreparedEvent> {
    let text = text.trim();
    if text.is_empty() || !crate::util::has_speakable_content(text) {
        return None;
    }
    Some(PreparedEvent {
        id: format!("e{id:04}"),
        kind: kind.to_string(),
        text: text.to_string(),
        at,
        end,
    })
}

/// Build the audio-staging pass. Speaker assignment is supplied as immutable
pub(crate) fn build_staging_prompt(
    layout: &Layout,
    engine: &str,
    bible: &Value,
    context: &Value,
    prepared: &PreparedChapter,
    continuity: Option<&Continuity>,
    sound: bool,
) -> Result<String> {
    let path = layout.script_prompt();
    let template = std::fs::read_to_string(&path)
        .with_context(|| format!("reading prompt template {}", path.display()))?;
    let map = load_map(layout)?;
    let palette = crate::ambience::palette_prompt(&map);
    let scene_words = crate::ambience::scene_prompt(&map);
    let pool = crate::audio_pool::load_pool(&layout.assets().join("effect-pool.json"));
    let effects = crate::ambience::effect_tags(&pool).join(", ");
    let injects = crate::ambience::inject_prompt(&crate::audio_pool::load_pool(
        &layout.assets().join("inject-pool.json"),
    ));
    let mut missed: Vec<String> = Vec::new();
    // The acting-mood vocabulary, rendered from the one table the mixer reads
    let mood_palette = crate::assemble::mood_palette();
    let mut body = template;
    // Section-bounded, so the English adapters' own INPUT 2/3 wording is
    // replaced too and no language-specific anchor has to match.
    if !replace_prompt_section(
        &mut body,
        "INPUT 2 —",
        "\nINPUT 3 —",
        "INPUT 2 — the chapter cast and `fixed_speakers`, the complete immutable source-id to speaker map returned by the attribution pass. Do not infer, change, or return a speaker. A source event with kind `system` is a game-system status readout already assigned to the reserved `System` speaker; read it as a panel and reproduce it verbatim, never as narration or a character.",
    ) {
        missed.push("INPUT 2 (staging)".into());
    }
    if !replace_prompt_section(
        &mut body,
        "INPUT 3 —",
        "\nTASK:",
        "INPUT 3 — the same prepared source events shown to the attribution pass. `kind` is authoritative; speakers are already fixed.",
    ) {
        missed.push("INPUT 3 (staging)".into());
    }
    replace_or_miss(
        &mut body,
        "{bible_json}",
        &bible_context(bible),
        &mut missed,
    );
    replace_or_miss(
        &mut body,
        "{cast_json}",
        &cast_context(context),
        &mut missed,
    );
    // The sound vocabularies render only where a template still carries them:
    // the rules that used them now live in `sound.txt`, and the automatic pass
    // leaves sound to its own call. Silent, because a template without them is
    // the expected shape, not a miss.
    body = body.replace("{music_palette}", &palette);
    // `{mood_palette}` is new: profiles written before it lack the placeholder
    body = body.replace("{mood_palette}", &mood_palette);
    // `{effect_tags}` is deprecated: the effect layer reads `scene` labels, and
    body = body.replace("{effect_tags}", &effects);
    // Same for `{scene_words}`, and for the same reason plus a second: this path
    body = body.replace("{scene_words}", &scene_words);
    body = body.replace("{inject_sounds}", &injects);
    replace_or_miss(
        &mut body,
        "{chapter_text}",
        &prepared.prompt_json,
        &mut missed,
    );
    render_nonverbal(&mut body, engine, &mut missed);
    body = body.replace("{\"speaker\": \"Narrator\", ", "{\"");
    if let Some(task) = body.find("TASK:") {
        let end = body
            .find("\nRULES:")
            .filter(|rules| *rules > task)
            .unwrap_or(body.len());
        body.replace_range(
            task..end,
            "TASK: return only the strict staging JSON defined at the end of this prompt.\n",
        );
    } else {
        missed.push("TASK:".into());
    }
    if !replace_prompt_section(
        &mut body,
        "1. Split on speaker turns:",
        "4. Keep segments short for TTS:",
        "1. Cover every prepared source event exactly once and in source order. A source\n   event may be split into consecutive segments for a long TTS line or a sound seam;\n   every split carries the same `source_id`. Never merge source events.\n2. `kind` is already decided. Use it only to understand the text. Do not return a\n   `kind`, `speaker`, roster, cast, or attribution field; the immutable map in INPUT 2\n   is attached by code after you return.\n3. Narrate every word exactly once. Never include the source headline. A dialogue\n   event and its surrounding narration are already separate source events. A\n   `system` event is a game-system status readout fixed to the `System` speaker:\n   keep its lines verbatim and never fold them into narration.\n",
    ) {
        missed.push("rules 1-3 (staging)".into());
    }
    // The sound rules (8-10) live only in the adapter's `sound.txt`. The
    // by-hand staging pass sounds a chapter inline, so it renders them here;
    // the automatic staging pass leaves sound to its own chapter-level call.
    if sound {
        body.push_str(&sound_rules(layout)?);
    } else if let Some(at) = body.find(MUSIC_RULE) {
        // A template still carrying rules 8-10 (one not yet re-released) is cut
        // back to the text the automatic staging pass owns.
        let end = body[at..]
            .find("\n---BIBLE---")
            .map(|n| at + n)
            .unwrap_or(body.len());
        body.replace_range(at..end, "");
    }
    warn_missing_sections("staging prompt", &missed);

    let contract = if sound {
        r#"
---STAGING OUTPUT CONTRACT---
Return ONE strict JSON object containing only `segments` and `fixes`:
{
  "segments": [{
    "source_id": "e0001",
    "text": "fixed/split speakable text; omit when unchanged",
    "mood": "one token from the mood palette below",
    "scene": "English place-time label",
    "music": "one token from the music palette in rule 8",
    "sound_after": "a sound name, names comma-separated for one combo, or tags:<tag,tag>; omit when nothing fires",
    "stop_after": "a sound name to fade out here, or tags:<tag,tag>; omit when nothing fires"
  }],
  "fixes": []
}

Emit a field only where it CHANGES. `mood`, `scene` and `music` are carried
forward: omit the key and the previous segment's value is used. `text` is for a
SPLIT or for an event changed under rule 5's allowed fixes: return the fixed
line in `text` when the event changed, and omit `text` on every other event
(code fills it from the prepared event character for character). Never restate
an event's text to correct a tone mark or a spelling outside rule 5. `fixes`
lists the edits rule 5 allows: a `before`/`after` pair, plus `source_id` when
rule 5 asks for it; leave it [] when no edits are needed. A value you do emit
replaces the carried one for that segment and every segment after it until the
next.

---MOOD PALETTE--- (one token, copied exactly)
{mood_palette}

Do not return `speaker`: `fixed_speakers` is authoritative and code attaches it.
The staging pass may split a source event or apply the fixes rule 5 allows, but
may never change its identity, drop an event, duplicate one, or move one out of
source order.

A split PARTITIONS its event: the halves, in source order, concatenated, must
spell the event's speakable text (rule 5 changes applied) exactly. Never repeat
the whole line on both halves, and never drop words — a split exists to put a sound seam between two different
halves of one line. Two different source events may carry identical text (a
street crowd hailing the same phrase on two lines); that is two events, not a
duplicate — answer each, and never merge them.

A source event whose `kind` is `thought` is a thought being thought, not a line
being spoken: voice it as its speaker like any line, reproducing it exactly
except for the fixes rule 5 allows — never add quote marks around it, and
never fold it into the narration. Thoughts read as interiority; a reflective
mood suits them unless the feeling says otherwise. Do not write a `sound_after` for a thought just to mark it: the
pack's own thought sound, if it declares one, is attached by code.

A source event whose `kind` is `system` is a game-system status readout fixed to
the `System` speaker: reproduce it exactly as written, including its line breaks,
and never fold it into narration or give it quotation marks.

Follow every audio, grammar, TTS, music and sound rule in this prompt.
"#
    } else {
        r#"
---STAGING OUTPUT CONTRACT---
Return ONE strict JSON object containing only `segments` and `fixes`:
{
  "segments": [{
    "source_id": "e0001",
    "text": "fixed/split speakable text; omit when unchanged",
    "mood": "one token from the mood palette below"
  }],
  "fixes": []
}

Emit a field only where it CHANGES. `mood` is carried forward: omit the key and
the previous segment's value is used. `text` is for a SPLIT or for an event
changed under rule 5's allowed fixes: return the fixed line in `text` when the event changed, and omit `text` on every other event (code fills it from the
prepared event character for character). Never restate an event's text to
correct a tone mark or a spelling outside rule 5. `fixes` lists the edits rule 5
allows: a `before`/`after` pair, plus `source_id` when rule 5 asks for it; leave
it [] when no edits are needed. A value you do emit replaces the carried one for
that segment and every segment after it until the next.

---MOOD PALETTE--- (one token, copied exactly)
{mood_palette}

Do not return `speaker`: `fixed_speakers` is authoritative and code attaches it.
The staging pass may split a source event or apply the fixes rule 5 allows, but
may never change its identity, drop an event, duplicate one, or move one out of
source order.

A split PARTITIONS its event: the halves, in source order, concatenated, must
spell the event's speakable text (rule 5 changes applied) exactly. Never repeat
the whole line on both halves, and never drop words. Two different source events may carry identical text (a
street crowd hailing the same phrase on two lines); that is two events, not a
duplicate — answer each, and never merge them.

A source event whose `kind` is `thought` is a thought being thought, not a line
being spoken: voice it as its speaker like any line, reproducing it exactly
except for the fixes rule 5 allows — never add quote marks around it, and
never fold it into the narration. Thoughts read as interiority; a reflective
mood suits them unless the feeling says otherwise.

A source event whose `kind` is `system` is a game-system status readout fixed to
the `System` speaker: reproduce it exactly as written, including its line breaks,
and never fold it into narration or give it quotation marks.

Follow every grammar and TTS rule in this prompt. Where the chapter is set,
what music plays under it, and which spot sounds fire at its seams are decided
by a separate sound pass over the finished chapter — you answer none of that
here.
"#
    };
    let contract = contract.replace("{mood_palette}", &mood_palette);
    apply_continuity(
        &mut body,
        continuity,
        if sound {
            Pass::Staging
        } else {
            Pass::StagingNoSound
        },
    );
    Ok(format!("{body}\n{contract}"))
}
