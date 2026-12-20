use serde_json::Value;

use crate::book::{Book, Node, NodeId, NodeKind};
use crate::contracts::{CrawlResult, SourceText};
use crate::functions::Pool;
use crate::ids::{ChapterId, Unit};
use crate::ledger::{LogEvent, LogKind};
use crate::runner::schedule::{self, Plan, Report};
use crate::steps::StepId;
use crate::workspace::Workspace;

pub(crate) const PRE: &str = r#"
return {
  point = "crawl.clean", params = { note = " [fixed]" },
  pre = function(ctx, input)
    ctx.log("pre on " .. ctx.step.step)
    ctx.warn("pre.ran", ctx.params.note)
    return { chapter = input.chapter, url = input.url, title = input.title,
             text = input.text .. ctx.params.note, language = input.language }
  end,
}
"#;

pub(crate) const POST: &str = r#"
return {
  point = "crawl.clean.post",
  post = function(ctx, output, input)
    assert(ctx.input.url == input.url, "the input is in the context")
    assert(ctx.artifacts.CrawlResult.title == input.title, "artifacts by contract")
    assert(ctx.book.Book.title == "mybook" and ctx.book.Cast.version == 0, "the book and the cast")
    assert(ctx.settings.crawl.crawler == "" and ctx.step.scope == "chapter", "settings and scope")
    assert(ctx.step.unit == "chapter " .. input.chapter and ctx.step.part == nil, "the unit")
    output.paragraphs[#output.paragraphs + 1] = "closed by " .. ctx.step.step
    return output
  end,
}
"#;

pub(crate) const GATE: &str = r#"
return {
  point = "crawl.clean.gate",
  gate = function(ctx, output)
    ctx.log(#output.paragraphs .. " paragraphs, attempt " .. ctx.step.attempt)
    ctx.warn("rolled", tostring(ctx.rand(5)))
    return { action = "next" }
  end,
}
"#;

pub(crate) const RETRY: &str = r#"
return {
  point = "crawl.clean.gate",
  gate = function(ctx)
    ctx.log("attempt " .. ctx.step.attempt .. " feedback " .. table.concat(ctx.feedback, "|"))
    return { action = "retry", code = "thin", feedback = "more", why = "too thin on attempt " .. ctx.step.attempt }
  end,
}
"#;

pub(crate) const EXIT_ON_TWO: &str = r#"
return {
  point = "crawl.clean.gate",
  gate = function(ctx, output)
    if output.title == "Two" then
      return { action = "exit", code = "bad_title", why = "Two is not a title" }
    end
    return { action = "next" }
  end,
}
"#;

pub(crate) const BROKEN: &str = r#"return { point = "crawl.clean", pre = function(ctx) error("the tidy function is broken") end }"#;

pub(crate) const NOT_AN_INPUT: &str =
    r#"return { point = "crawl.clean", pre = function() return { text = "x" } end }"#;

pub(crate) const SLOW: &str = r#"
return {
  point = "crawl.clean",
  pre = function(ctx, input)
    local n = 0
    for i = 1, 20000000 do n = n + i end
    return input
  end,
}
"#;

/// A root with the core origin and a workspace named `mybook`.
pub(crate) struct Rig {
    pub(crate) root: tempfile::TempDir,
}

impl Rig {
    pub(crate) fn new() -> Rig {
        let root = tempfile::tempdir().unwrap();
        let core = root.path().join("origins").join("core");
        std::fs::create_dir_all(&core).unwrap();
        std::fs::write(
            core.join("manifest.lua"),
            "return { name = \"core\", version = \"1.0.0\", functions = {} }\n",
        )
        .unwrap();
        Workspace::create(root.path(), "mybook").unwrap();
        Rig { root }
    }

    /// Puts a chapter in the book the way `crawl.extract` will: a node in the
    /// tree, and a `CrawlResult` for it.
    pub(crate) fn chapter(&self, url: &str, title: &str, text: &str) -> ChapterId {
        let mut ws = Workspace::open(self.root.path(), "mybook").unwrap();
        let id = ChapterId::from_url(url);
        let mut book: Book = ws.get(&Unit::Book, None).unwrap().unwrap();
        if !book.chapters().contains(&id) {
            let ordinal = book.chapters().len() as u32 + 1;
            book.tree.push(Node {
                id: NodeId::Chapter { id },
                kind: NodeKind::Chapter,
                ordinal,
                title: title.to_owned(),
                url: Some(url.to_owned()),
                chapter: None,
                children: Vec::new(),
            });
            ws.put(&Unit::Book, &book).unwrap();
        }
        ws.seed(
            StepId::CrawlExtract,
            &Unit::Chapter { id },
            &CrawlResult {
                chapter: id,
                url: url.to_owned(),
                title: title.to_owned(),
                text: text.to_owned(),
                language: "en".to_owned(),
            },
        )
        .unwrap();
        id
    }

    /// Ships a function the workspace does not attach: a binding reaches it by id.
    pub(crate) fn opt_in(&self, name: &str, source: &str) {
        std::fs::write(
            self.root
                .path()
                .join("workspaces")
                .join("mybook")
                .join("functions")
                .join(format!("{name}.lua")),
            source,
        )
        .unwrap();
    }

    /// Gives the workspace a function and lists it in its manifest.
    pub(crate) fn function(&self, name: &str, source: &str) {
        let at = self
            .root
            .path()
            .join("workspaces")
            .join("mybook")
            .join("functions");
        std::fs::write(at.join(format!("{name}.lua")), source).unwrap();
        let mut listed: Vec<String> = std::fs::read_dir(&at)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".lua") && name != "manifest.lua")
            .map(|name| format!("{:?}", format!("functions/{name}")))
            .collect();
        listed.sort();
        let text = format!(
            "return {{ name = \"mybook\", functions = {{{}}} }}\n",
            listed.join(", ")
        );
        std::fs::write(at.join("manifest.lua"), text).unwrap();
    }

    pub(crate) fn setting(&self, path: &str, value: Value) {
        let mut ws = Workspace::open(self.root.path(), "mybook").unwrap();
        let mut settings = ws.settings().clone();
        settings.set(path, value).unwrap();
        ws.set_settings(settings).unwrap();
    }

    pub(crate) fn open(&self) -> (Workspace, Pool) {
        schedule::open(
            self.root.path(),
            &self.root.path().join("origins"),
            "mybook",
        )
        .unwrap()
    }

    pub(crate) fn plan(&self) -> Plan {
        let (ws, pool) = self.open();
        schedule::plan(&ws, &pool, None, None, StepId::MergeMix).unwrap()
    }

    pub(crate) fn go(&self) -> Report {
        let (mut ws, pool) = self.open();
        let plan = schedule::plan(&ws, &pool, None, None, StepId::MergeMix).unwrap();
        schedule::go(&mut ws, &pool, &plan).unwrap()
    }

    pub(crate) fn events(&self) -> Vec<LogEvent> {
        let (ws, _) = self.open();
        ws.ledger().events().to_vec()
    }
}

pub(crate) fn unit(id: ChapterId) -> Unit {
    Unit::Chapter { id }
}

pub(crate) fn text_of(rig: &Rig, id: ChapterId) -> Option<SourceText> {
    let (ws, _) = rig.open();
    ws.get(&unit(id), Some(StepId::CrawlClean)).unwrap()
}

/// The events by kind, as `artifact:accepted` and the like.
pub(crate) fn kinds(events: &[LogEvent]) -> Vec<String> {
    events
        .iter()
        .map(|event| match &event.kind {
            LogKind::Op { .. } => "op".to_owned(),
            LogKind::Artifact { record } => format!("artifact:{:?}", record.status).to_lowercase(),
            LogKind::Verdict {
                action, code, by, ..
            } => format!(
                "verdict:{}:{}:{}",
                action.name(),
                code.as_deref().unwrap_or("-"),
                by.as_deref().unwrap_or("kernel")
            ),
            LogKind::Failed { failure, .. } => format!("failed:{}", failure.code),
            LogKind::Job { worker, state, .. } => format!("job:{}:{worker}", state.name()),
        })
        .collect()
}
