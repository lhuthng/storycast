use serde_json::{json, Value};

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

pub(crate) const TOC: &str = r#"
return {
  point = "crawl.discover",
  http = true,
  program = function(ctx)
    local page = ctx.http.get(ctx.input.crawl.site)
    local title = html.select(page.text, "h1")[1].text
    local tree = {}
    for _, row in ipairs(html.select(page.text, "ol li a[href]")) do
      local url = row.attrs.href
      tree[#tree + 1] = { id = { node = "chapter", id = chapter_id(url) }, kind = "chapter",
                          ordinal = #tree + 1, title = row.text, url = url }
    end
    return { title = title, source = ctx.input.crawl.site, tree = tree }
  end,
}
"#;

pub(crate) const PAGE: &str = r#"
return {
  point = "crawl.fetch",
  http = true,
  program = function(ctx)
    local page = ctx.http.get(ctx.input.chapter.url)
    return { pages = { { url = page.url, status = page.status, headers = page.headers, body = page.body } } }
  end,
}
"#;

pub(crate) const TEXT: &str = r#"
return {
  point = "crawl.extract",
  store = true,
  program = function(ctx)
    local parts = {}
    for _, page in ipairs(ctx.input.pages) do
      parts[#parts + 1] = html.select(ctx.store.get(page.body.hash), ".prose")[1].text
    end
    return { chapter = ctx.step.id, url = ctx.input.pages[1].url, title = "Tiny",
             text = table.concat(parts, "\n"), language = "vi" }
  end,
}
"#;

/// The spec's provider example (§12), with a test base and private access.
pub(crate) const MANIFEST: &str = r#"return {
  name = "openrouter",
  runtime = { kind = "http", wire = "openai-chat" },
  endpoint = { base = "__BASE__", auth = { secret = "openrouter" } },
  models = { "x/a", "x/b" },
  capabilities = { json = "schema", context = 200000,
                   reasoning = { max = 8000, default = 0 } },
  limits = { rpm = 60, tpm = 200000, concurrency = 4 },
  cost = { ["in"] = 0.3, out = 1.2 },
  policy = { timeout = 120, transport_retries = 3, backoff = { 2, 30 },
             breaker = { fails = 5, skip = 300 } },
  calls = { ["digest.translate"] = { model = "x/b", temperature = 0.2,
                                      max_out = 4096, reasoning = 0 } },
  allow_private = true,
}
"#;

/// The body the local server gives to `/v1/chat/completions`, with the
/// content put in by the test.
pub(crate) const SERVER_ANSWER: &str = r#"{"model":"x/a","choices":[{"message":{"content":__CONTENT__},"finish_reason":"stop"}],"usage":{"prompt_tokens":12,"completion_tokens":4}}"#;

pub(crate) const TRANSLATE: &str = r#"
return {
  point = "digest.translate",
  prompt = { { name = "how", order = 10, text = "Translate to the target language." } },
  post = function(ctx, raw) return { text = raw.text } end,
}
"#;

pub(crate) const REPAIR: &str = r#"
return {
  point = "digest.repair",
  prompt = { { name = "how", order = 10, text = "Translate to the target language." } },
  post = function(ctx, raw) return { text = raw.text, edits = raw.edits } end,
}
"#;

pub(crate) const RETRY_ONCE: &str = r#"
return {
  point = "digest.repair.gate",
  gate = function(ctx)
    if ctx.step.attempt == 1 then
      return { action = "retry", code = "thin", feedback = "More care." }
    end
    return { action = "next" }
  end,
}
"#;

/// One page of a chapter, as the tests' site serves it.
pub(crate) fn prose(body: &str) -> String {
    format!("<html><h1>Tiny</h1><div class=\"prose\">{body}</div></html>")
}

/// One answer the local server gives to a path.
#[derive(Clone)]
pub(crate) struct Answer {
    pub(crate) path: &'static str,
    pub(crate) status: u16,
    pub(crate) headers: Vec<(&'static str, String)>,
    pub(crate) body: Vec<u8>,
}

impl Answer {
    /// A page of 200.
    pub(crate) fn page(path: &'static str, body: &str) -> Answer {
        Answer {
            path,
            status: 200,
            headers: Vec::new(),
            body: body.as_bytes().to_vec(),
        }
    }

    /// A redirect to `location`.
    pub(crate) fn to(path: &'static str, status: u16, location: &str) -> Answer {
        Answer {
            path,
            status,
            headers: vec![("location", location.to_owned())],
            body: Vec::new(),
        }
    }
}

/// A local HTTP server on 127.0.0.1 that answers the paths it is given and
/// 404 for any other. It counts the requests it saw.
pub(crate) struct Server {
    pub(crate) base: String,
    hits: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

type Responder = std::sync::Arc<dyn Fn(usize, &Value) -> Vec<Answer> + Send + Sync>;

impl Server {
    /// Starts the server and gives `pages` its address, so a page can link to another.
    pub(crate) fn start(pages: impl FnOnce(&str) -> Vec<Answer>) -> Server {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let answers = std::sync::Arc::new(pages(&base));
        Server::serve(
            listener,
            base,
            std::sync::Arc::new(move |_, _| answers.as_ref().clone()),
        )
    }

    /// Starts a server whose answer to each request is picked from the
    /// request body (the first argument is the request's 1-based number).
    pub(crate) fn responding(
        responder: impl Fn(usize, &Value) -> Vec<Answer> + Send + Sync + 'static,
    ) -> Server {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        Server::serve(listener, base, std::sync::Arc::new(responder))
    }

    fn serve(listener: std::net::TcpListener, base: String, responder: Responder) -> Server {
        use std::io::{Read, Write};
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        let hits = Arc::new(AtomicUsize::new(0));
        let count = hits.clone();
        // The thread lives as long as the tests do.
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut text = Vec::new();
                let mut byte = [0u8];
                while matches!(stream.read(&mut byte), Ok(1)) {
                    text.push(byte[0]);
                    if text.ends_with(b"\r\n\r\n") {
                        break;
                    }
                }
                // Drain the body first: closing with unread bytes resets the connection.
                let head = String::from_utf8_lossy(&text);
                let mut left = head
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().ok())
                            .flatten()
                    })
                    .unwrap_or(0);
                let mut body = Vec::new();
                let mut buf = [0u8; 4096];
                while left > 0 {
                    let want = left.min(buf.len());
                    match stream.read(&mut buf[..want]) {
                        Ok(0) | Err(_) => break,
                        Ok(read) => {
                            body.extend_from_slice(&buf[..read]);
                            left -= read;
                        }
                    }
                }
                let hit = count.fetch_add(1, Ordering::SeqCst) + 1;
                let request: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                let answers = responder(hit, &request);
                let path = String::from_utf8_lossy(&text)
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or("/")
                    .to_owned();
                let answer = answers.iter().find(|answer| answer.path == path);
                let status = answer.map_or(404, |answer| answer.status);
                let mut out = format!("HTTP/1.1 {status} {}\r\n", reason(status));
                if let Some(answer) = answer {
                    for (name, value) in &answer.headers {
                        out.push_str(&format!("{name}: {value}\r\n"));
                    }
                }
                let body = answer.map_or(Vec::new(), |answer| answer.body.clone());
                out.push_str(&format!(
                    "content-length: {}\r\nconnection: close\r\n\r\n",
                    body.len()
                ));
                let _ = stream.write_all(out.as_bytes());
                let _ = stream.write_all(&body);
            }
        });
        Server { base, hits }
    }

    pub(crate) fn hits(&self) -> usize {
        self.hits.load(std::sync::atomic::Ordering::SeqCst)
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        301 => "Moved Permanently",
        302 => "Found",
        404 => "Not Found",
        429 => "Too Many Requests",
        _ => "Answer",
    }
}

/// A root with the core origin and a workspace named `mybook`.
pub(crate) struct Rig {
    pub(crate) root: tempfile::TempDir,
}

impl Rig {
    pub(crate) fn new() -> Rig {
        crate::host::hurry();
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

    /// Copies the repository's core origin into the rig, functions and all.
    pub(crate) fn core(&self) {
        copy(
            &shipped("core"),
            &self.root.path().join("origins").join("core"),
        );
    }

    /// Ships a pack origin with `assets = "assets/"`, its files written
    /// relative to the pack folder (`assets/sounds.lua`, `assets/files/<hash>`).
    pub(crate) fn pack(&self, name: &str, files: &[(&str, &str)]) {
        let dir = self.root.path().join("origins").join("packs").join(name);
        std::fs::create_dir_all(dir.join("functions")).unwrap();
        std::fs::write(
            dir.join("manifest.lua"),
            format!(
                "return {{ name = {name:?}, version = \"1.0.0\", assets = \"assets/\", functions = {{}} }}\n"
            ),
        )
        .unwrap();
        for (path, source) in files {
            let at = dir.join(path);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, source).unwrap();
        }
    }

    /// Ships an adapter origin for `language` with its vocabulary file.
    pub(crate) fn adapter_vocab(&self, language: &str, lua: &str) {
        let dir = self
            .root
            .path()
            .join("origins")
            .join("adapters")
            .join(language);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("manifest.lua"),
            format!("return {{ name = \"{language}\", functions = {{}} }}\n"),
        )
        .unwrap();
        std::fs::write(dir.join("vocab.lua"), lua).unwrap();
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

    /// Puts a chapter in the tree with a `SourceText` of its lines, in `vi`.
    pub(crate) fn seed_source(&self, text: &str) -> ChapterId {
        let id = self.chapter("https://e.com/1", "One", text);
        let mut ws = Workspace::open(self.root.path(), "mybook").unwrap();
        let paragraphs: Vec<String> = text.lines().map(str::to_owned).collect();
        ws.seed(
            StepId::CrawlClean,
            &unit(id),
            &SourceText {
                chapter: id,
                title: "One".to_owned(),
                language: "vi".to_owned(),
                paragraphs,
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

    /// Ships a provider named `test` whose `model.lua` is `lua` with
    /// `__BASE__` replaced by `base`, and names it in the settings.
    pub(crate) fn provider_at(&self, lua: &str, base: &str) {
        let dir = self
            .root
            .path()
            .join("origins")
            .join("engines")
            .join("test");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("model.lua"), lua.replace("__BASE__", base)).unwrap();
        self.setting("models.llm", json!("test"));
    }

    /// Ships a TTS engine named `tts` at `base`, with one voice file of
    /// `(id, tags, negative tags)` entries, and names it in the settings.
    pub(crate) fn engine(&self, base: &str, voices: &[(&str, &[&str], &[&str])]) {
        let dir = self.root.path().join("origins").join("engines").join("tts");
        std::fs::create_dir_all(dir.join("voices")).unwrap();
        let list = |tags: &[&str]| {
            tags.iter()
                .map(|tag| format!("{tag:?}"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let mut entries = String::new();
        for (id, tags, negative) in voices {
            entries.push_str(&format!(
                "  {{ id = {id:?}, languages = {{ \"en\" }}, tags = {{ {} }}, negative_tags = {{ {} }}, clips = {{ {{ hash = {:?} }} }} }},\n",
                list(tags),
                list(negative),
                "a".repeat(64)
            ));
        }
        std::fs::write(
            dir.join("voices").join("all.lua"),
            format!("return {{\n{entries}}}\n"),
        )
        .unwrap();
        let manifest = format!(
            r#"return {{
  name = "tts",
  runtime = {{ kind = "http", wire = "storycast-tts" }},
  endpoint = {{ base = {base:?} }},
  capabilities = {{ languages = {{ "en" }}, tokens = {{ "laugh" }},
    moods = {{ mode = "none" }}, seed = true, format = "wav",
    chars_per_second = {{ min = 1, max = 1000 }} }},
  voices = {{ "voices/all.lua" }},
  allow_private = true,
}}
"#
        );
        std::fs::write(dir.join("model.lua"), manifest).unwrap();
        self.setting("models.engine", json!("tts"));
    }

    /// Ships a crawler named `tiny` whose manifest lists `files`, and lets
    /// it reach the local server.
    pub(crate) fn crawler(&self, files: &[(&str, &str)]) {
        let dir = self
            .root
            .path()
            .join("origins")
            .join("crawlers")
            .join("tiny");
        std::fs::create_dir_all(dir.join("functions")).unwrap();
        let listed: Vec<String> = files.iter().map(|(path, _)| format!("{path:?}")).collect();
        std::fs::write(
            dir.join("manifest.lua"),
            format!(
                "return {{ name = \"tiny\", version = \"1.0.0\", allow_private = true, functions = {{{}}} }}\n",
                listed.join(", ")
            ),
        )
        .unwrap();
        for (path, source) in files {
            std::fs::write(dir.join(path), source).unwrap();
        }
    }

    /// Names the crawler and the site, so the crawl steps can run.
    pub(crate) fn crawl_to(&self, site: &str) {
        self.setting(
            "crawl",
            json!({ "crawler": "tiny", "site": site, "params": {} }),
        );
    }

    /// Puts the repository's `crawlers/storya` under the rig's origins, as
    /// the tests' crawler is, and lets it reach the local server.
    pub(crate) fn storya(&self, site: &str) {
        let dir = self
            .root
            .path()
            .join("origins")
            .join("crawlers")
            .join("storya");
        copy(&shipped("crawlers/storya"), &dir);
        let manifest = dir.join("manifest.lua");
        let text = std::fs::read_to_string(&manifest).unwrap();
        let patched = text.replacen("return {", "return { allow_private = true,", 1);
        assert!(patched.contains("allow_private = true"), "{text}");
        std::fs::write(&manifest, patched).unwrap();
        self.setting(
            "crawl",
            json!({ "crawler": "storya", "site": site, "params": {} }),
        );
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
            LogKind::Call { verdict, .. } => format!("call:{}", verdict.name()),
            LogKind::Jump { from, to, .. } => format!("jump:{from}->{to}"),
        })
        .collect()
}

/// A folder of the repository's `origins/`, found by walking up from the
/// crate: the crate sits at `backend/crates/bm-kernel` or in `tmp/`.
pub(crate) fn shipped(folder: &str) -> std::path::PathBuf {
    use std::path::{Path, PathBuf};
    fn find(dir: &Path, folder: &str, left: usize) -> PathBuf {
        let found = dir.join("origins").join(folder);
        if found.join("manifest.lua").is_file() {
            return found;
        }
        assert!(
            left > 0,
            "no origins/{folder}/manifest.lua above this crate"
        );
        find(dir.parent().unwrap(), folder, left - 1)
    }
    find(Path::new(env!("CARGO_MANIFEST_DIR")), folder, 6)
}

fn copy(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let from = entry.unwrap().path();
        let to = to.join(from.file_name().unwrap());
        if from.is_dir() {
            copy(&from, &to);
        } else {
            std::fs::copy(&from, &to).unwrap();
        }
    }
}
