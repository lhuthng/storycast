use super::excerpt::content_language;
use super::excerpt::excerpt_rule;
use super::prompts::PreparedChapter;
use super::quotes::attributes_speech;
use super::quotes::hands_off_to_quote;
use super::*;
/// The attribution prompt's view of the chapter: dialogue and thought events it
pub(crate) fn attribution_view(prepared: &PreparedChapter) -> String {
    let mut narration_ids = Vec::new();
    let mut narration_events = Vec::new();
    let mut dialogue_events = Vec::new();
    let mut thought_events = Vec::new();
    let mut system_events = Vec::new();
    for (i, event) in prepared.events.iter().enumerate() {
        if event.kind == "system" {
            system_events.push(json!({"id": event.id, "text": event.text}));
            continue;
        }
        if !matches!(event.kind.as_str(), "dialogue" | "thought") {
            narration_ids.push(json!(event.id));
            narration_events.push(json!({"id": event.id, "text": event.text}));
            continue;
        }

        // Whether the narration at `at` is *a speech tag handing the floor to
        let hands_off = |at: usize| -> bool {
            prepared.events.get(at).is_some_and(|candidate| {
                candidate.kind == "narration"
                    && hands_off_to_quote(&candidate.text)
                    && prepared.events[at + 1..]
                        .first()
                        .is_some_and(|next| matches!(next.kind.as_str(), "dialogue" | "thought"))
            })
        };
        let next_narration = prepared.events[i + 1..]
            .iter()
            .position(|candidate| candidate.kind == "narration")
            .map(|offset| i + 1 + offset);
        // **The tag, from THIS event's point of view.** The old field was a
        let tag_context = if (i > 0) && hands_off(i - 1) {
            json!("previous_context")
        } else if next_narration.is_some_and(|at| {
            // Reacting to this quote *by attributing it*. A narration that only
            !hands_off(at)
                && prepared
                    .events
                    .get(at)
                    .is_some_and(|n| attributes_speech(&n.text))
        }) {
            json!("following_context")
        } else {
            Value::Null
        };

        let context = |range: std::ops::Range<usize>| {
            let start = range.start;
            prepared.events[range]
                .iter()
                .position(|candidate| candidate.kind == "narration")
                .map(|offset| {
                    let candidate = &prepared.events[start + offset];
                    json!({"id": candidate.id, "text": candidate.text})
                })
                .unwrap_or(Value::Null)
        };
        let entry = json!({
            "decided_by": tag_context,
            "id": event.id,
            "text": event.text,
            "previous_context": context(i.saturating_sub(1)..i),
            "following_context": context(i + 1..prepared.events.len()),
        });
        if event.kind == "thought" {
            thought_events.push(entry);
        } else {
            dialogue_events.push(entry);
        }
    }
    let view = json!({
        "narration_ids": narration_ids,
        "narration_events": narration_events,
        "dialogue_events": dialogue_events,
        "thought_events": thought_events,
        "system_events": system_events,
        // The rules themselves live in the prompt template, where the rest of
        "note": "Return `speakers` for every `dialogue_events` and `thought_events` id, except any you also list in `not_speech` — a span that is not somebody talking or thinking: a quoted title or term, or an unquoted narrator aside — judged from the context around it. A `thought_events` entry is an unquoted passage in the thinker's own voice (including an unquoted dash-led paragraph such as `-Where is this? ...`; a dash can also mark quoted speech, chants or sound effects): answer with the character thinking it, never Narrator and never the addressee. `system_events` are game-system status readouts assigned by code to the reserved `System` speaker: read them for names and context and never answer their ids. All context and every id in `narration_ids` are spoken by Narrator unless you nominate the id in the optional   `thoughts` map (`{id: canonical thinker}` for a narration event that opens with a dash or ellipsis, optionally inside parentheses, and is an inner thought or reaction — never a chant, sound effect or plain action); `narration_events` are those same prose events with their `id` and `text`: read them for names and context, and never answer them in `speakers`. When `system_events` is non-empty, include `\"System\"` in `roster` (code also adds it). Each entry's first field, `decided_by`, names the context that holds that quote's own tag: `previous_context`, `following_context`, or null when neither side tags it. Read it before anything else in the entry.",
    });
    serde_json::to_string_pretty(&view).unwrap_or_else(|_| "[]".into())
}

/// Replace one bounded prompt section when the live template still has it.
pub(crate) fn replace_prompt_section(
    body: &mut String,
    start_marker: &str,
    end_marker: &str,
    replacement: &str,
) -> bool {
    let Some(start) = body.find(start_marker) else {
        return false;
    };
    let Some(end) = body[start..].find(end_marker).map(|n| start + n) else {
        return false;
    };
    body.replace_range(start..end, &format!("{replacement}\n"));
    true
}

/// Replace `needle` and record it when it was absent.
pub(crate) fn replace_or_miss(
    body: &mut String,
    needle: &str,
    replacement: &str,
    missed: &mut Vec<String>,
) {
    if !body.contains(needle) {
        missed.push(head_chars(needle, 48).to_string());
        return;
    }
    *body = body.replace(needle, replacement);
}

/// Read an adapter-owned attribution file when present; absent means built-in.
fn optional_prompt(path: &std::path::Path) -> Result<Option<String>> {
    if !path.is_file() {
        return Ok(None);
    }
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("reading prompt template {}", path.display()))?;
    Ok(Some(text))
}

/// Warn, once, about every section a prompt build expected to rewrite but did
pub(crate) fn warn_missing_sections(which: &str, missed: &[String]) {
    if missed.is_empty() {
        return;
    }
    eprintln!(
        "{which}: {} code-side override(s) did not match the template, so the \
         profile's own text is in use: {}",
        missed.len(),
        missed.join("; ")
    );
}

/// Which of the two rounds a continuity block is written for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pass {
    Attribution,
    /// Staging with sound inline: the manual flow, which sounds a chapter here.
    Staging,
    /// Staging with no sound: the automatic flow, where a separate sound pass
    /// owns the place, the music and the beds, so this note omits them.
    StagingNoSound,
}

/// The part a prompt is being built for, when a chapter is staged in windows.
pub(crate) struct Continuity<'a> {
    /// 0-based window index.
    pub(crate) index: usize,
    pub(crate) total: usize,
    /// Every earlier part's summary, oldest first. Empty for the first part,
    pub(crate) plot: &'a [String],
}

impl Continuity<'_> {
    /// `---PART 2 OF 5---`, and what it means for the round being asked for.
    fn note(&self, pass: Pass) -> String {
        let (index, total) = (self.index + 1, self.total);
        match pass {
            Pass::Attribution => format!(
                "---PART {index} OF {total}---\n\
                 This chapter is longer than one pass can carry, so it is staged in {total} parts \
                 and you are seeing part {index}. A later pass sees the events after yours, and the \
                 finished script is assembled from every part's answer. Answer for the events in \
                 front of you and nothing else: do not summarise the chapter, do not round it off, \
                 and do not write an ending, because the prose in front of you continues past your \
                 last event.\n\
                 Return one more field beside the contract above:\n\
                 \x20 \"summary\": \"2-4 sentences on what this part establishes — who speaks, where \
                 it happens, what changes — written for the pass after yours, which has not seen \
                 these events and cannot look them up\"\n"
            ),
            Pass::Staging => format!(
                "---PART {index} OF {total}---\n\
                 This is part {index} of {total} of one chapter, and the events in front of you are \
                 all you stage. Two rules change, and only these two:\n\
                 - Do not round the prose off. The story continues past your last event, so write \
                 no ending and no closing beat.\n\
                 - A `loop`ed bed may run past the end of your part and be closed by a later one. \
                 Close it here if the scene moves on inside your part; leave it open if it does \
                 not, and the gate reads the chapter whole before it complains.\n\
                 `scene` and `music` are carried forward within this part only, so name the place \
                 and the bed again on your first event where they continue what came before.\n"
            ),
            Pass::StagingNoSound => format!(
                "---PART {index} OF {total}---\n\
                 This is part {index} of {total} of one chapter, and the events in front of you are \
                 all you stage. One rule changes:\n\
                 - Do not round the prose off. The story continues past your last event, so write \
                 no ending and no closing beat.\n"
            ),
        }
    }

    /// The summaries of every part before this one.
    fn plot_so_far(&self) -> String {
        if self.plot.is_empty() {
            return String::new();
        }
        let mut out = format!(
            "\n---PLOT SO FAR--- (parts 1..{}, for reference only — the events above are what you \
             answer for)\n",
            self.index
        );
        for (i, summary) in self.plot.iter().enumerate() {
            out.push_str(&format!("PART {}: {}\n", i + 1, squeeze_ws(summary)));
        }
        out
    }

    /// The whole block, for a prompt that has no placeholder to put it in.
    fn block(&self, pass: Pass) -> String {
        format!("\n{}{}", self.note(pass), self.plot_so_far())
    }
}

/// Append the continuity block to a finished prompt body, or nothing when the
pub(crate) fn apply_continuity(body: &mut String, continuity: Option<&Continuity>, pass: Pass) {
    // A one-window chapter adds nothing, and has nothing to remove either: a part
    if let Some(c) = continuity {
        body.push_str(&c.block(pass));
    }
}

/// Build the constrained attribution pass.
pub(crate) fn build_attribution_prompt(
    layout: &Layout,
    bible: &Value,
    prepared: &PreparedChapter,
    continuity: Option<&Continuity>,
    previously: Option<&str>,
) -> Result<String> {
    let path = layout.prompt();
    let template = std::fs::read_to_string(&path)
        .with_context(|| format!("reading prompt template {}", path.display()))?;
    let mut missed: Vec<String> = Vec::new();
    let mut body = template;
    let prompts_dir = layout.prompts_dir();
    let rules_override = optional_prompt(&prompts_dir.join("attribution-rules.txt"))?;
    let contract_override = optional_prompt(&prompts_dir.join("attribution-contract.txt"))?;
    // Section-bounded, so the English adapters' own INPUT 2 wording is
    // replaced too and no language-specific anchor has to match.
    if !replace_prompt_section(
        &mut body,
        "INPUT 2 —",
        "\nTASK:",
        "INPUT 2 — the prepared chapter as source-ordered lists. `narration_ids` are prose events spoken by `Narrator` unless you nominate one in `thoughts`; `narration_events` repeat that prose with its `id` and `text`, and you read it for names and context. `dialogue_events` are the quoted lines, `thought_events` are unquoted first- or second-person passages carved out of narration, and `system_events` are game-system status readouts fixed by code to the reserved `System` speaker. Assign a speaker to every `dialogue_events` and `thought_events` id; never answer `narration_ids` or `system_events` ids in `speakers`. Optionally nominate narration ids that are inner thoughts in `thoughts` (id -> canonical thinker), as the contract describes. Each entry carries the stable `id` your answer keys on and its text without quote delimiters.",
    ) {
        missed.push("INPUT 2 (attribution)".into());
    }
    replace_or_miss(
        &mut body,
        "This is the CONTEXT pass: you read one\nchapter and report WHO is in it and WHAT it is about — the cast and the story.\nYou do NOT write the script. A second pass does that, and it is handed your answer\nas its cast list, so be exact about names and about the surface forms the chapter\nuses: everything downstream is resolved against what you return here.",
        "This is the ATTRIBUTION pass: prepared narration, dialogue and thought events are already separated deterministically. Resolve the chapter cast and assign one immutable voice to every event. You do NOT stage audio, choose music, or write segments; the next pass is handed this exact speaker map.",
        &mut missed,
    );
    replace_or_miss(
        &mut body,
        "`roster` is the cast list the second pass must attribute against: canonical\n   names only, plus \"Narrator\" when the chapter has narration.",
        "`roster` is the cast list the next pass consumes: canonical names and the\n   reserved `Anonymous` speaker, plus \"Narrator\" when the chapter has narration\n   and \"System\" when `system_events` is non-empty.",
        &mut missed,
    );
    replace_or_miss(
        &mut body,
        "{bible_json}",
        &bible_context(bible),
        &mut missed,
    );
    replace_or_miss(
        &mut body,
        "{chapter_text}",
        &attribution_view(prepared),
        &mut missed,
    );

    if let Some(task) = body.find("TASK:") {
        let end = body
            .find("\nRULES:")
            .filter(|rules| *rules > task)
            .unwrap_or(body.len());
        body.replace_range(
            task..end,
            "TASK: return only the strict attribution JSON defined at the end of this prompt.\n",
        );
    } else {
        missed.push("TASK:".into());
    }
    if let Some(rules) = rules_override.as_deref() {
        if !replace_prompt_section(
            &mut body,
            "1. mentions is chapter-local",
            "3. TITLE:",
            rules.trim_end(),
        ) {
            missed.push("rules 1-2 (attribution)".into());
        }
    } else {
        if !replace_prompt_section(
            &mut body,
            "1. mentions is chapter-local",
            "2. new_characters",
            "1. `mentions` is chapter-local evidence, not a chapter-wide identity table.\n   Include only exact, name-bearing surface forms that identify the same owner\n   wherever they occur. Omit pronouns, descriptions of garb, body or age, and\n   context-dependent role or address terms such as `Đồ nhi`, `đệ tử`, `sư tôn`,\n   or `sư phụ`: different scenes in one chapter can give the same form different\n   owners. A bare title is the same kind of local: `lão tổ`, `trưởng lão`,\n   `đại nhân` address whoever holds the office in this chapter, and the bible's\n   `proper_aliases` list is hints from past chapters, never an override. A\n   mention never determines who speaks a quote; use the explicit tag in the\n   quote's nearby narration first.\n",
        ) {
            missed.push("rule 1 (mentions)".into());
        }
        if !replace_prompt_section(
            &mut body,
            "2. new_characters",
            "3. TITLE:",
            "2. `new_characters` and `new_aliases` are for established identities. A quote\n   whose speaker cannot be identified at all is an anonymous dialogue speaker, not\n   a new character: never create one for a pronoun or for a role that never speaks.\n   A fixed label the chapter itself uses as a name — `Vân mẫu`, `Mẹ Vân` — is a\n   speaking identity, so describe it in `new_characters`. A description of garb,\n   body, age or species — `Nữ tử áo đen`, `Lão giả`, `người áo đen` — is not a\n   name and never ties a figure to a Bible character: if the chapter does not name\n   that figure, cast them as `Anonymous`. Never report a description in\n   `new_aliases`, and never a bare title either: a title is an office someone\n   holds for a scene, not an identity, so the bible keeps no alias that is only\n   a title. Every speaker in `roster` other than `Narrator`, `System` and `Anonymous`\n   must have an entry in `new_characters` or already be in INPUT 1. `System` is\n   reserved for game-system readouts and is never a `new_character`.\n",
        ) {
            missed.push("rule 2 (new_characters)".into());
        }
    }
    warn_missing_sections("attribution prompt", &missed);

    let content_language = content_language(layout);

    let builtin_contract = r#"
---ATTRIBUTION OUTPUT CONTRACT---
Return ONE strict JSON object, never markdown or commentary:
{
  "title": "3-8 word chapter title in {content_language}, as rule 3 of this prompt defines it; do not start it with the source's chapter-heading word (`Chương`, `Chapter`)",
  "atmosphere": "1-2 sentences in {content_language}",
  "excerpt": "{excerpt}",
  "roster": ["Narrator", "canonical character name", "Anonymous"],
  "mentions": {"exact name-bearing source form": "canonical character name"},
  "new_characters": [{
    "name": "canonical proper name",
    "personality": "English, 1 sentence voice-relevant trait",
    "voice_hint": "REQUIRED. MUST start with a gender/age head: adult male | adult female | boy | girl | elderly male | elderly female | unknown — then an optional trait. Read the head from the text: a kinship noun, honorific, pronoun or description decides it. Use `unknown` only when the text truly gives nothing, never as a default.",
    "tags": ["lowercase single tokens"],
    "proper_aliases": []
  }],
  "new_aliases": {},
  "not_speech": ["e0012"],
  "speakers": {
    "e0002": "canonical character name",
    "e0003": "Anonymous",
    "e0012": "Narrator"
  },
  "thoughts": {}
}

The prepare step's split is authoritative for WHERE the quote marks are, not for
WHAT they contain: `narration_ids` are spoken by `Narrator` unless you nominate
one in `thoughts`, and `system_events` are game-system status readouts attached
to the reserved `System` speaker by code (their text is also there to read for
names and context), so return exactly one `speakers` entry for every
`dialogue_events` and `thought_events` id, in source order, and nothing else —
no narration or system ids, no invented ids, no dropped line.
- Every `dialogue_events` id maps to a canonical character name or the reserved
  name `Anonymous`. Dialogue must NEVER map to Narrator, even when the speaker is
  uncertain, even for a greeting, and even when nobody in the line is named.
- Every `thought_events` id is an inner thought — an unquoted passage in the
  thinker's own voice — so it maps to the character **thinking** it, using the
  same `speakers` map: never Narrator, never the addressee. The thinker is the
  viewpoint character, the character whose head the scene is in: the `I` of a
  first-person passage, or the nearby character whose thought or reaction a
  third-person passage reports
  — the `you` of `You know no one is going to come visit you` mused over a
  consort is hers, not a stranger's. If no cast member thinks it, give it
  `Anonymous`. An unquoted dash-led paragraph (`-Where is this? ...`) is inner
  monologue or reaction too: assign it to the character thinking it, never
  Narrator. Quoted dash lines, crowd chants and sound effects are not thoughts.
- OPTIONAL `thoughts` map: nominate narration events (`narration_ids`) that are
  inner thoughts or reactions, mapping the event id to the canonical name of the
  character thinking it. Nominate only a narration event that opens with a dash
  (`—What on Earth is this? ...`) or ellipsis (`…Why did I...`), optionally
  inside parentheses (`(-Maybe it is made of pure gold?!)`), and is the
  thinker's own voice or reaction; never ordinary action, description, a
  narrator aside, a crowd chant or a sound effect. The code refuses nominations
  that cover most of the narration, so name only the clear standalone thoughts.
  A nominated id must be a narration event and must not be listed in `speakers`
  or `not_speech`; its speaker comes from this map, and the character must be in
  `roster` (describe a new one in `new_characters`). Return `{}` or omit the map
  when no narration event is a thought.
- `system_events` are game-system status readouts (`Race:`, `Name:`, `Owner:`,
  `HP:`, `MP:`, `Title:`, `Level:`, `Skill:`, `Quest:`). Code
  assigns the reserved `System` speaker; never answer their ids, never create a
  `System` `new_character`, and read them for names and context (a `Name:` field
  names the character it describes, not the speaker of the readout). Include
  `\"System\"` in `roster` when `system_events` is non-empty (code also adds it).
- The ONE exception: a quoted span that is not somebody talking. A title, a
  technique, a term, a panel label, a song name — `cuốn sách "Khải hoàn"`, a
  quoted skill in a system panel, `Tràng "cuồng phong bạo vũ"`. The preparer
  called it dialogue only because a quote mark opened it; it has to be given to
  somebody, and that somebody would be invented. Judge these from the context
  beside the span, never from the words alone: a title sits inside prose that
  continues the sentence on both sides, while a real speech is followed by a
  tag (`hắn hỏi`) or stands alone as a person's line. When a span is one, list
  its id in `not_speech`; the code then reads it as narration and ignores
  whatever `speakers` says about it, so list an id only when you mean it.
  Retracting the last line a speaker had makes that speaker unused, so drop it
  from `roster` in the same answer — a roster entry nobody speaks is refused.
   Quote marks alone decide nothing here: the same words spoken aloud
   (`"Ngươi đọc 'Yêu Đại Giới' chưa?"`) are real dialogue and stay with a
   character.
- A passage voiced `I`/`my`/`me` is that thinker's own voice and stays a
  thought, whatever the prose around it does: a third-person narrator rendering
  it does not make it narration. `I need to just get this job done.` and `Hope
  my old man's eating properly.` are the thinker, never the Narrator — never
  list them in `not_speech`.
- Retract only these two shapes. A passage that **names its thinker in third
  person** (`Maomao's thinking was…`, `But Maomao, who had been making her way
  just fine as an apothecary, thank you very much, saw it solely as so much
  trouble.`) is narration about them, not their thought — even with an aside
  tucked inside — so list it in `not_speech`.
  Never voice a character saying their own name in third person.
- Or a narrator aside to the reader (`let us call them…`, `you see`, a `you reap
  what you sow` maxim): list it in `not_speech` like a title. These are
  `we`/`you`-voiced, never `I`-voiced.
- A quoted hail that names only the person it is addressed to — `\"Dịch sư
  phụ.\"`, `\"Sư tôn.\"`, `\"Đồ nhi!\"` — is spoken BY someone else TO that
  person, so it is a person and never Narrator. If no cast member is tagged
  saying it, it is crowd dialogue: give it `Anonymous`. A name occurring inside
  a quote is never the reason to choose a speaker.
- Two dialogue lines may spell out exactly the same text — a street hailing the
  same person twice on two consecutive lines. They are two events with two ids:
  answer both, and never merge, drop, or reuse one answer for the other.
- **A run of dialogue events with no narration between them is not one speech
  by default.** Each event gets its own speaker. Keep one speaker across the run
  only when the lines are one continuous utterance: the sentence runs on, the
  same first-person voice and addressee carry through, or the preparer split one
  multi-paragraph speech. Give a line a different speaker when it answers the
  previous line, opens with a vocative naming the other character, changes
  stance, or contradicts the previous line. Use the nearest tagged narration
  before and after the run as anchors. Never give a whole run one name because
  no narrator interrupts, and never alternate mechanically. Correct attribution
  to the person who actually says the line is the goal; a conversation that
  merely sounds plausible is not evidence.
- **Resolve every quote from its surrounding context.** Read the narration
  immediately before and after it, any tag inside the run, the vocative or
  addressee, and the nearest tagged lines. The surrounding context decides the
  speaker. The order of the lines, a plausible-sounding exchange, and the
  previous speaker are never evidence by themselves. A name inside the quote is
  the listener unless the quote claims it in the first person.
- `Anonymous` is the one speaker for a person the source never names — a street
  crowd, a shopkeeper, a voice in the dark, a figure the chapter only describes
  by garb, body or age. Every unnamed speaker is `Anonymous`; never number them,
  never invent a second one, and never describe them as a character. Someone
  unnamed is not a Bible character and `Anonymous` never appears in `mentions`.
  Choose a named cast member only when the dialogue tag, self-reference or
  surrounding action actually names one — `Anonymous` is the answer to "nobody
  is named", not to "I am unsure".
- **`decided_by` is already resolved for you, and it is the first thing to
  read.** It names the context holding this quote's own explicit named dialogue
  tag: `"previous_context"` means the narration before the quote hands the floor
  to it, `"following_context"` means the narration after it attributes the quote
  just made, and `null` means neither side has a tag and you resolve the speaker
  from the quote itself and the scene. Read that context. `"following_context"`
  proves the line belongs to that tag's subject even when the quote only
  addresses `Sư tôn` — `"Sư tôn, chính là nơi này." Lạc Lan Tuyết vẻ mặt trịnh
  trọng nói.` is hers. A narration on the other side which ends in a speech verb
  and a colon (`… nàng đành kiên trì gật đầu nói:`) is that *next* quote's tag, so
  it names the speaker of the line after this one, never of this one, and
  `decided_by` will not point at it. The context objects beside each quote are
  evidence for that id; they are never themselves speaker-map entries.
- **A name inside the quote is evidence when the quote claims it in the first
  person, and no evidence otherwise.** `the heirloom of Ren land, my house` —
  "my house Ren" — is the speaker saying whose house they belong to, so the
  speaker is `Kaito Ren`, and that is stronger than any name in the narration
  around it. The same goes for `my guild`, `my brother`, `my master`. What is
  *not* evidence is a name the quote merely addresses or mentions in the second
  person: `\"Master.\"` or `\"Your Highness, this is the place.\"` names the
  LISTENER, so never the speaker. `Master`, `Young Master`, `Elder`, `Lady`,
  `Princess` and similar forms are scenario-dependent, so they are never a
  reason on their own and belong in no `mentions` entry.
- Worked example, one chapter's own words, `decided_by` deciding it:
  ```
  e0009 narration  \"… Kaito Ren … stared at Elara and asked, word by word:\"
  e0010 dialogue   \"You say the seal of House Ren is mine, the heirloom of Ren land, and he took it to pave the stairs?\"
  e0011 narration  \"Seeing her master's anger, Elara … she could only nod and say:\"
  ```
  `e0010.decided_by` is `\"previous_context\"`, so e0009 tags it and the answer is
  `Kaito Ren` — even though e0009's last name before the verb is Elara, and even
  though e0011 opens by naming Elara. e0011 ends in `say:` and tags e0012, not
  e0010. The quote's own `seal of House Ren` agrees. Answering `Elara` here is
  wrong twice over: it takes the next line's tag, and it reads the addressee as
  the speaker.
- Quoted game-system notifications are dialogue for the character who reads or
  says them. Unquoted status readouts are prepared as `system_events` and spoken
  by the reserved `System` speaker; code assigns that speaker, so never answer
  their ids and never create a `System` `new_character`. Read them for names and
  context. Include `"System"` in `roster` when `system_events` is non-empty (code
  also adds it).
- `roster` contains Narrator when narration exists, System when system readouts
  exist, every named speaker used, and `Anonymous` when the chapter has an
  unnamed speaker. It must not contain a character who never speaks.
- Every value in `speakers` and every entry in `roster` is the character's
  **`name` from INPUT 1, copied exactly** — never a form the chapter happens to
  use. When a character's `proper_aliases` list holds the form you can see in the
  prose (`Ninh Huyền Vũ` under `Huyền Vũ lão tổ`, `Lạc Ly` under `Doãn Lạc Ly`,
  `Sở Cuồng sư` under `Sở Cuồng`), answer with the canonical `name` and put the
  surface form in `mentions`. The bible's `name` is canonical even when the
  chapter spells it differently: when the prose says `Kaito Ren` and INPUT 1
  has `Kaito`, answer `Kaito`, never the chapter's spelling. A description in that list is not a name: do not
  use it to name a figure the chapter only describes. An alias where a canonical
  name belongs is refused, which costs the whole round: a rejected answer is
  re-asked from scratch, so copying the chapter's spelling is slower than
  reading the bible.
- Correctness priority is `speakers` first, title second, and cast metadata last.
  Give every named speaker in `roster` a `new_characters` entry (unless it is
  already in INPUT 1) with a `voice_hint` whose head is the gender/age read from
  the text; a named speaker left out is synthesized as `unknown` and rolls an
  arbitrary voice, so describing them is the cheaper answer. Never emit a nameless
  character object. `mentions` is optional evidence; omit uncertain rows rather
  than inventing an owner. A free-form trait may follow the head after the head.
"#;
    let contract = match contract_override.as_deref() {
        Some(text) => text.to_string(),
        None => builtin_contract.to_string(),
    };
    let contract = contract
        .replace("{content_language}", &content_language)
        .replace("{excerpt}", &excerpt_rule(&content_language));
    apply_continuity(&mut body, continuity, Pass::Attribution);
    // The one cross-chapter memory the attribution pass gets. Identity is the
    if let Some(previously) = previously {
        body.push_str(&format!(
            "\n---PREVIOUSLY--- (the chapter before this one; identity context only — resolve \
             names and strangers against it, but answer only for the events in front of you)\n\
             {previously}\n"
        ));
    }
    // **The rules go above the data, not below it.** The contract used to be
    Ok(match body.find("---CHAPTER---") {
        Some(at) => format!("{}{}\n{}", &body[..at], contract, &body[at..]),
        None => format!("{body}\n{contract}"),
    })
}
