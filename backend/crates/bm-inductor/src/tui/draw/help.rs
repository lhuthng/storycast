//! Help overlay.
use crate::tui::{
    app::{App, HitTarget, ListTarget},
    style::centered_padded,
};
use ratatui::{
    style::{Color, Style},
    text::{Line, Span},
    widgets::{Clear, Paragraph},
};

pub(crate) fn draw_help(f: &mut ratatui::Frame, app: &mut App, scroll: usize) {
    let area = centered_padded(f.area(), 84, 32, 1);
    f.render_widget(Clear, area);
    app.add_hit_region(
        area,
        HitTarget::List {
            kind: ListTarget::Help,
            row_start: 0,
            row_y: area.y + 1,
        },
    );

    let bold = app.style_bold(Color::White);
    let dim = Style::default().fg(Color::DarkGray);
    let mut lines: Vec<Line> = Vec::new();
    let section = |lines: &mut Vec<Line>, name: &str| {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(name.to_string(), bold)));
    };

    section(&mut lines, "Navigation");
    for (k, v) in [
        ("↑ ↓  k j", "move the machine cursor"),
        ("f", "cycle visible pane focus"),
        (
            "mouse",
            "click rows/panes · wheel scrolls · double-click activates",
        ),
        (
            "M",
            "hand the mouse back to the terminal — drag to select and copy, \
             press M again for click-to-select",
        ),
        (
            "K",
            "task ledger: every task, its failure detail, and a re-queue key",
        ),
        (
            "i",
            "inspect the selected machine (probe output, capabilities)",
        ),
        (
            "P",
            "work policy: which stages the selected box may run, in priority order",
        ),
        (
            "z",
            "park the selected box (or wake it): it takes nothing new, finishes the task it \
             is on, and lets its TTS sidecar go so the ~2.85 GB it holds goes back to the \
             box. Press again to put it back to work",
        ),
        (
            "g",
            "draw the Machines pane as a rack — the inductor's console, the boxes it drives, \
             and the bus between them — instead of the table. The Workers pane goes away \
             while it is up; `g` again brings both back",
        ),
        (
            "↑ ↓ ← →",
            "in the rack, move on it: ↑↓ a whole row of boxes, ←→ one box. The console stays \
             put at the left and the boxes move past it. With the table up ↑↓ move \
             the cursor and ←→ steps the Logs filter",
        ),
        (
            "Tab / J",
            "background jobs: running against queued, elapsed time, activity. Tab opens it \
             from any screen that has not spent the key on tabs of its own (the sound editor, \
             the jobs view itself) and comes back to the screen it was pressed on",
        ),
        ("D / :digest", "digest manager: every chapter, manual digest by clipboard"),
        (
            ":script",
            "script inspection: every digested chapter, its segments with their speakers, and `s` to \
             re-point one — the guided form of :speaker. The suggestion list puts the chapter's own \
             roster first, then everyone else alphabetically; type to filter, PgUp/PgDn to page",
        ),
        (
            "L / :llm",
            "LLM providers: add a key, set the endpoint and model, switch the \
             active one; `n` names one of your own — a gateway or a proxy, with \
             its URL. The next offer carries the active key+model, so this is \
             the whole sync — no restart, no second file",
        ),
        (
            "c",
            "crawl view: what this crawl reads and what is wrong with it — Enter shows the \
             whole configuration",
        ),
        ("R", "system overview: preview everything"),
        ("PgUp PgDn", "page through the log   (G returns to newest)"),
        ("r", "refresh now"),
        ("?", "this help"),
        (
            "C",
            "cycle the palette: default → dim → mono (state words are always shown, so nothing depends on colour)",
        ),
        ("q", "quit"),
    ] {
        lines.push(Line::from(vec![
            Span::styled(format!("  {k:<12}"), app.style(Color::Cyan)),
            Span::raw(v.to_string()),
        ]));
    }

    section(&mut lines, "The command line");
    for v in [
        "`:` opens the command line: words like :add :reconcile :backend :stop",
        "or :quit (letters like :m :B :X still work). Every action runs from",
        "here — no single key can fire anything destructive, so a stray",
        "keypress is always safe.",
        "Actions that need more input (add machine, provision, translate, crawl)",
        "open their normal prompt or confirm after Enter.",
    ] {
        lines.push(Line::from(Span::styled(format!("  {v}"), dim)));
    }
    section(&mut lines, "Commands");
    // Rendered from the word table, so a word and its explanation cannot
    for w in crate::tui::input::command::WORDS
        .iter()
        .filter(|w| w.desc.is_some())
    {
        let mut head = match w.key {
            Some(k) => format!(":{k}  :{}", w.names[0]),
            None => format!(":{}", w.names[0]),
        };
        for a in &w.names[1..] {
            head.push_str(&format!(" :{a}"));
        }
        lines.push(Line::from(vec![
            Span::styled(format!("  {head:<30}"), app.style(Color::Cyan)),
            Span::raw(w.desc.unwrap_or("").to_string()),
        ]));
    }
    lines.push(Line::from(Span::styled(
        "  backend logs live in .bm/inductor.log and .bm/agent.log",
        Style::default().fg(Color::DarkGray),
    )));

    section(&mut lines, "Backing out (Esc)");
    for v in [
        "Screens come in two kinds, and Esc means one thing to each.",
        "A **layer** is drawn over another screen: a confirmation, the `:` line,",
        "the voice picker, a model list. Esc leaves it and lands on the screen",
        "underneath — which is the one that raised it, not the dashboard.",
        "Layers nest, so `Cast → picker → swap confirmation` unwinds in three",
        "presses, one screen at a time.",
        "A **place** is a screen you are standing in: the dashboard, the ledger,",
        "the cast table, the sound editor. The screen under those is the",
        "dashboard, so Esc (or `q`) closes them back to it.",
        "One wall, in other words: `Esc` goes back exactly one step, and the",
        "dashboard is the floor.",
    ] {
        lines.push(Line::from(Span::styled(format!("  {v}"), dim)));
    }

    section(&mut lines, "Task ledger (K)");
    for v in [
        "Filter with a few letters, Enter for the full failure reason.",
        "←/→ step the facet bar on the counts line: all, the four stages, then",
        "queued, active, done, shelved, failed, abandoned. Arrows rather than",
        "letters because every letter on this screen types into the filter, and",
        "the two narrowings compose: facet render plus `41` is chapter 41's",
        "render rows. `Ctrl-U` clears both halves at once.",
        "`abandoned` is computed, not a state: a row that is assigned or running",
        "whose box has stopped beating. Those rows are tinted, and the counts",
        "line says how many there are.",
        "Taking work back off a box that left: `x` releases the highlighted row",
        "(refused on a row nobody holds), `X` releases it even from a box that is",
        "still answering — the work is not lost, it is spoken twice — `W` takes",
        "everything one box holds, after naming the box and the row count, and",
        "`A` requeues every assignment whose worker went quiet.",
        "u retries the highlighted row; F force re-runs it. R requeues every",
        "merge (render cache kept); E re-renders everything, asking first.",
        "Capitals, so lowercase keeps typing into the filter.",
    ] {
        lines.push(Line::from(Span::styled(format!("  {v}"), dim)));
    }

    section(&mut lines, "Voice picker (:swap) and cast overview (:cast)");
    for v in [
        "Step 1 picks a character, step 2 picks a voice. :cast shows the",
        "whole cast at once, read-only — swapping happens only in the picker.",
        "Step 2 and the overview open in audition focus (see below); step 1",
        "types every letter. Accents are ignored, so \"thai son\" finds",
        "\"Thái Sơn\".",
        "Step 2 groups the voices. Auto Assign comes first — one group per set",
        "of sample-pool tags, in alphabetical order, emptiest voice at the top of",
        "each group. Unique voices follow, by name.",
        "A row shows its gender and who already speaks with it: one name, then a",
        "count of the rest. A pool tag still filters (\"young\"), as do accent,",
        "language and style.",
        "The overview is speaker, voice, and how many other speakers share it.",
        "`x` on a shared row keeps that voice for that speaker and moves the",
        "rest to free voices of their own (same gender first), asking first.",
        "Enter advances or applies; Esc goes back one step.",
    ] {
        lines.push(Line::from(Span::styled(format!("  {v}"), dim)));
    }

    section(
        &mut lines,
        "Auditioning a voice (picker step 2 and cast overview)",
    );
    for v in [
        "Three keys — `t`, `T`, `^T` — or three words — `:current`, `:try`,",
        "`:another` — and none of them assign anything. `t` plays any",
        "rendered segment of the speaker's current voice: cached audio,",
        "no synthesis; if nothing is rendered yet, it synthesizes one line",
        "instead. In the picker `t` never follows the cursor; in the cast",
        "overview it follows the highlighted speaker.",
        "`T` plays that same speech with the pointed voice: the one",
        "deliberate generation, and the only way to hear two voices on the",
        "same sentence before either is assigned. Inductor down: this box",
        "synthesizes it instead, so no worker needs to be on. The render is",
        "kept for a minute, so pressing `T` again on that same sentence and",
        "voice replays it instead of paying for another one.",
        "`^T` changes to another rendered segment of the speaker's own",
        "voice and plays that segment — it does not audit a fresh line. It",
        "synthesizes only when no other rendered segment exists; the chosen",
        "one is shown above the list.",
        "Keys or filter, never both: both screens open in audition focus,",
        "where `t`/`T`/`^T` play and any other letter focuses the filter",
        "instead. While the filter is focused every letter types — `t`/`T`",
        "included — and the keys go quiet (the words still audition from",
        "the command line). `^R` focuses explicitly; `Esc` blurs back to",
        "the audition keys.",
        "Enter on a voice locks that sentence: later auditions keep it instead of",
        "another random pick. None of these assign anything — only the confirm",
        "after Enter changes the cast.",
        "The line index is read once per session (a hundred scripts) and starts",
        "building when the screen opens, not when you press the key.",
        "Playback is afplay, one sample at a time; a new one stops the last.",
        "The audio comes back from the inductor as bytes, so it is written to a",
        "single temp file that each audition overwrites and exiting removes. The",
        "repo is never touched, and the file sits next to the speaker even when",
        "the inductor is on another box.",
    ] {
        lines.push(Line::from(Span::styled(format!("  {v}"), dim)));
    }

    section(&mut lines, "Sound design (:sound)");
    for v in [
        "Three layers, one tab each: effects (place beds, picked by the scene",
        "map's rules), music (tracks, picked by the palette) and injects (spot",
        "effects the script places by name). ←→ or Tab switches tab.",
        "a adds an entry, e edits the whole entry, l retunes its own level, and",
        "d removes it. The line you type is key=value and is prefilled with the",
        "values actually in force: name=, files=, tags=, plus the fields the",
        "layer has — looped on effects, mode/hold/dur_s on injects. An inject's",
        "dur_s is re-probed from the clip rather than typed, because it is a",
        "fact about the clip and a typed number drifts from the file.",
        "REMOVE IS DISABLED FOR ANYTHING STILL IN USE. A scene names tags, not",
        "sounds, so a sound the scene map can still reach would go quiet rather",
        "than fail if it were dropped — the status column and the line under the",
        "table name every rule, palette value or chapter that still reaches the",
        "highlighted entry, and the action bar marks d as unavailable. Clear the",
        "reference (scene-map.json, or re-digest the script) and it becomes",
        "removable. Removing never deletes a clip: the registry is the pool.",
        "A level here is the third rung of a ladder: the sound's own trim × the",
        "layer's master (shown in the header) × the :mix volume. An absent level",
        "is 1.0, so a pool written before the field existed mixes as it did.",
        "The registries are hand-formatted and their _note is documentation, so",
        "an edit rewrites only the entry it touched and leaves the rest of the",
        "file byte for byte. The merge runs here and picks the change up at",
        "once; a worker running a digest uses the copy it was provisioned with,",
        "so re-provision a box whose pools have changed.",
    ] {
        lines.push(Line::from(Span::styled(format!("  {v}"), dim)));
    }

    section(&mut lines, "Machines, Workers and Stats (dashboard)");
    for v in [
        "Machines reads `machine · kind · ip`: the box's handle, where it came",
        "from (aws for an EC2-launched box, rmt for one reached by ssh, local for",
        "this host), and the address to reach it. The `policy` column is the",
        "box's work order at a glance (`M>R>D>C`; a lower-case letter is off).",
        "Workers lists every live box: alias, machine, stage, chapter,",
        "progress, cpu %, ram % + used GiB (a dash until the agent measures).",
        "Stats sits beside Tasks: rows are workers, columns the four stages,",
        "each number completed tasks of that stage on that worker. The eta",
        "column is measured here, not reported — the stage's median task",
        "duration scaled by the beat's unworked fraction, a dash with no",
        "history yet. Both panes are full-tier only; the compact tier keeps",
        "Logs readable instead.",
        "`g` draws the Machines pane as a rack instead of a table: the",
        "inductor's console at the top left, a bus running down from it, and",
        "each box drawn as a server in a frame, hanging off that bus. As many",
        "rows of servers as the terminal has room for. **The Workers pane is not",
        "shown while the rack is up** — a box already carries the animal its",
        "worker reports, the task and the chapter, so the list underneath would",
        "be the same facts twice. Its rows go to the rack.",
        "A box's art takes the stage's colour, the one the Workers pane used:",
        "cyan for render, magenta for digest, blue for crawl, green for merge.",
        "Idle is grey, a box that has never answered is a darker grey, and a",
        "fault is red whatever it was doing when it broke.",
        "↑↓ walk a row of the rack and ←→ walk one box; the console is anchored",
        "at the left, so it is the boxes that move past it. The rack says how",
        "many boxes it did not fit rather than dropping them silently.",
        "The bus is not decoration: the inductor dials every box and nothing",
        "dials back, so there is no box-to-box edge in the picture to have.",
    ] {
        lines.push(Line::from(Span::styled(format!("  {v}"), dim)));
    }

    section(&mut lines, "Work policy (P)");
    for v in [
        "Each machine picks its own next task. The list shows the four stages —",
        "merge, render, digest, crawl — most-preferred first, all enabled by",
        "default. The scheduler takes the first *enabled* stage that has work on",
        "that box, and falls to the next when it has none.",
        "↑↓ move the cursor; Space picks a row up and the arrows carry it up or",
        "down the order, Space drops it; Enter toggles a stage on or off. Every",
        "change saves at once, so there is no unsaved state to lose on Esc.",
        "A stage is also gated by what the box can actually do: a worker without",
        "ffmpeg or sox reports no `merge` capability (the beds need ffmpeg, every",
        "voice treatment needs sox), so merge stays off there until a provision",
        "installs both (or you install them yourself).",
    ] {
        lines.push(Line::from(Span::styled(format!("  {v}"), dim)));
    }

    section(&mut lines, "Digest manager (D)");
    for v in [
        "Every chapter the ledger knows, as numbers. Dimmed rows already have a",
        "script; `f` hides them, `Enter` opens one, `Esc` closes. The numbers are a",
        "grid, so ←/→ step one chapter and ↑/↓ step a whole row.",
        "The manual digest exists for when no backend is available — a rate-limited",
        "fallback, a 503 from the model, or simply a model you already have open in",
        "a browser. `Enter` on a chapter puts its next prompt on the clipboard;",
        "paste it into any model, copy the answer, press `v` here. A chapter opens",
        "on its proofread, that buys the cast prompt, and the cast buys the script —",
        "each copied for you the same way; the last `v` finishes the chapter.",
        "`c` re-copies the current prompt.",
        "It is the *same* digest, not a looser one: the prompts and the validators",
        "are the worker's own, and the result is reported to the inductor exactly as",
        "a worker reports it. So an answer the automatic path would refuse is refused",
        "here too — with the validator's own complaint on the screen, which is what",
        "to paste back into the model when it gets something wrong.",
        "Redoing a chapter that is already digested is supported and expected: the",
        "inductor compares the new script with the old one, re-renders the takes",
        "whose inputs changed and re-merges the chapter. A re-digest that changes",
        "nothing invalidates nothing.",
        "If a worker is digesting that chapter at the same time, finishing here wins:",
        "the row is marked done and the box's own report is dropped when it arrives.",
        "`:off` stops digest work on *every* machine at once — for when the backends are",
        "rate-limited and there is no point offering the stage. It saves each box's own",
        "policy first, and `:on` puts that back: a box whose digest was already off stays",
        "off, and one that was never given a policy gets none back. So `:on` is \"recover\",",
        "not \"enable\" — which is why it refuses outright if there is no snapshot to restore,",
        "and why the snapshot is a file: an inductor restart in between cannot silently",
        "switch digest back on with no way to undo it.",
        "On the manager's list the same switch is on two keys: `x` for off, `s` for the",
        "restore. They run the very same command the `:` words do, so there is one",
        "implementation and two ways in.",
    ] {
        lines.push(Line::from(Span::styled(format!("  {v}"), dim)));
    }

    section(&mut lines, "Outside the TUI");
    for v in [
        "The AWS *console* is the only thing the dashboard cannot stand in for:",
        "creating the IAM user, its access key, the SSH keypair and the security",
        "group are AWS's own browser pages. Everything the tool owns is here —",
        "`:` :login stores the console's CSV, :discover reads the account into",
        ".bm/aws.json, :up launches and links, :pool shows the account, :down",
        "terminates and takes the boxes' records with them, :prov onboards. An",
        "EC2 public IP changes on every stop/start",
        "and spot relaunch — a drifted box is now re-pointed automatically when",
        "the account is read (:pool, and once at startup), matched by instance id;",
        ":relink is still there to force it by hand. Each repair is logged.",
        "No step of an AWS pool needs a terminal —",
        "the CLI still keeps `aws up --dry-run`, a no-call preview of the launch.",
        "While the console work is not done yet, `:login` and `:discover` say what",
        "is missing rather than failing obscurely.",
    ] {
        lines.push(Line::from(Span::styled(format!("  {v}"), dim)));
    }

    section(&mut lines, "Notes");
    for v in [
        "Swap voice deletes only that speaker's cached segments, drops the stale",
        "mp3s and requeues render + merge. Every other character keeps its cache.",
        "A swap runs at once, even with boxes mid-play: a take already out is",
        "refused when it lands, so nothing has to stop first.",
        "Enrolled clones always pass, because they were vetted on enrolment.",
        "Below 100x32 the Tasks pane folds into the footer so Logs keeps its rows;",
        "below 76x20 the dashboard is replaced by a size notice, because a clipped",
        "dashboard is worse than an honest one.",
        "Jobs run in the background: the interface never blocks, and a second copy of",
        "the same operation is refused while the first is still in flight.",
    ] {
        lines.push(Line::from(Span::styled(format!("  {v}"), dim)));
    }

    let block = super::pane_block(app, "Help — Esc or ? to close · ↑↓ scroll");
    let inner_h = area.height.saturating_sub(2) as usize;
    let max = lines.len().saturating_sub(inner_h);
    let offset = scroll.min(max) as u16;
    f.render_widget(Paragraph::new(lines).block(block).scroll((offset, 0)), area);
}
