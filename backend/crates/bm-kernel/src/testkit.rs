use base64::Engine as _;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::rc::Rc;

use crate::book::{Book, Node, NodeId, NodeKind};
use crate::chain::Chain;
use crate::contracts::{CrawlResult, SourceText};
use crate::ids::{ChapterId, Unit};
use crate::ledger::{LogEvent, LogKind};
use crate::lua::{Limits, Vm};
use crate::provider::Provider;
use crate::runner::schedule::{self, Plan, Report};
use crate::steps::StepId;
use crate::workspace::Workspace;
use mlua::Value as LuaValue;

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

/// A root with the core script package and a workspace named `mybook`.
pub(crate) struct Rig {
    pub(crate) root: tempfile::TempDir,
    provider: RefCell<Option<(String, String)>>,
    vocab: RefCell<Option<(String, String)>>,
    packs: RefCell<Vec<String>>,
}

impl Rig {
    pub(crate) fn new() -> Rig {
        crate::host::hurry();
        let root = tempfile::tempdir().unwrap();
        let core = root
            .path()
            .join("library")
            .join("scripts")
            .join("core")
            .join("1.0.0")
            .join("functions");
        std::fs::create_dir_all(&core).unwrap();
        for name in [
            "clean.lua",
            "prepare.lua",
            "assemble.lua",
            "cast.lua",
            "lines.lua",
            "mix.lua",
            "sound_takes.lua",
        ] {
            std::fs::copy(
                shipped("core").join("functions").join(name),
                core.join(name),
            )
            .unwrap();
        }
        Workspace::create(root.path(), "mybook").unwrap();
        Rig {
            root,
            provider: RefCell::new(None),
            vocab: RefCell::new(None),
            packs: RefCell::new(Vec::new()),
        }
    }

    /// Copies the repository's core script package into the rig.
    pub(crate) fn core(&self) {
        let core = self
            .root
            .path()
            .join("library")
            .join("scripts")
            .join("core")
            .join("1.0.0");
        copy(&shipped("core"), &core);
    }

    /// Ships a pack origin with `assets = "assets/"`, its files written
    /// relative to the pack folder (`assets/sounds.lua`, `assets/files/<hash>`).
    pub(crate) fn pack(&self, name: &str, files: &[(&str, &str)]) {
        let dir = self.root.path().join("origins").join("packs").join(name);
        std::fs::create_dir_all(&dir).unwrap();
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
        self.packs.borrow_mut().push(name.to_owned());
    }

    /// Ships one prompt or map function in an adapter origin.
    pub(crate) fn adapter_script(&self, adapter: &str, name: &str, source: &str) {
        let dir = self
            .root
            .path()
            .join("origins")
            .join("adapters")
            .join(adapter);
        std::fs::create_dir_all(dir.join("functions")).unwrap();
        std::fs::write(
            dir.join("manifest.lua"),
            format!("return {{ name = {adapter:?} }}\n"),
        )
        .unwrap();
        std::fs::write(dir.join("functions").join(format!("{name}.lua")), source).unwrap();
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
            format!("return {{ name = {language:?}, functions = {{}} }}\n"),
        )
        .unwrap();
        std::fs::write(dir.join("vocab.lua"), lua).unwrap();
        *self.vocab.borrow_mut() = Some((language.to_owned(), lua.to_owned()));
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

    /// Ships a script the workspace does not attach yet: a binding replaces
    /// with it by id.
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

    /// Gives the workspace a script.
    pub(crate) fn function(&self, name: &str, source: &str) {
        let at = self
            .root
            .path()
            .join("workspaces")
            .join("mybook")
            .join("functions");
        std::fs::write(at.join(format!("{name}.lua")), source).unwrap();
    }

    pub(crate) fn setting(&self, path: &str, value: Value) {
        let mut ws = Workspace::open(self.root.path(), "mybook").unwrap();
        let mut settings = ws.settings().clone();
        settings.set(path, value).unwrap();
        ws.set_settings(settings).unwrap();
    }

    /// Supplies a provider named `test` whose `model.lua` is `lua` with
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
        *self.provider.borrow_mut() = Some((lua.to_owned(), base.to_owned()));
        self.setting("models.llm", json!("test"));
    }

    /// Supplies a TTS engine named `tts` with a shell driver that answers the
    /// protocol with `voices` (each an `(id, tags)` pair), and names it in the
    /// settings. The driver records every request in `requests.jsonl`.
    pub(crate) fn engine(&self, voices: &[(&str, &[&str])]) {
        self.engine_accepts(voices, true, true);
    }

    /// Like `engine`, with the voice materials the driver accepts.
    pub(crate) fn engine_accepts(&self, voices: &[(&str, &[&str])], clips: bool, prompt: bool) {
        let dir = self.root.path().join("origins").join("engines").join("tts");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let voices_json: Vec<Value> = voices
            .iter()
            .map(|(id, tags)| {
                json!({
                    "id": id,
                    "languages": ["en"],
                    "tags": tags,
                })
            })
            .collect();
        let describe = json!({
            "ok": true,
            "languages": ["en"],
            "tokens": ["laugh"],
            "moods": {},
            "seed": true,
            "format": "wav",
            "chars_per_second": { "min": 1, "max": 1000 },
            "accepts": { "clips": clips, "prompt": prompt },
        });
        std::fs::write(dir.join("describe.json"), format!("{describe}\n")).unwrap();
        let listed = json!({ "ok": true, "voices": voices_json });
        std::fs::write(dir.join("voices.json"), format!("{listed}\n")).unwrap();
        std::fs::write(
            dir.join("prepare.json"),
            "{\"ok\":true,\"state\":{\"id\":\"prepared\"},\"ready\":true}\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("status.json"),
            "{\"ok\":true,\"state\":{\"id\":\"prepared\"},\"ready\":true}\n",
        )
        .unwrap();
        self.speak_audio(&fixture_wav(1.0));
        let script = r#"#!/bin/sh
DIR=$(dirname "$0")
while IFS= read -r line; do
  printf '%s\n' "$line" >> "$DIR/requests.jsonl"
  op=$(printf '%s' "$line" | sed -n 's/.*"op":"\([^"]*\)".*/\1/p')
  case "$op" in
    describe) cat "$DIR/describe.json" ;;
    voices) cat "$DIR/voices.json" ;;
    prepare) cat "$DIR/prepare.json" ;;
    status) cat "$DIR/status.json" ;;
    speak)
      count=$(cat "$DIR/speak_count" 2>/dev/null || echo 0)
      count=$((count + 1))
      printf '%s' "$count" > "$DIR/speak_count"
      f="$DIR/speak_$count.json"
      if [ ! -f "$f" ]; then f="$DIR/speak_last.json"; fi
      cat "$f"
      ;;
    *) printf '{"ok":false,"error":"unknown op"}\n' ;;
  esac
done
"#;
        std::fs::write(dir.join("driver.sh"), script).unwrap();
        std::fs::write(
            dir.join("model.lua"),
            "return {\n  name = \"tts\",\n  runtime = { command = { \"/bin/sh\", \"driver.sh\" } },\n}\n",
        )
        .unwrap();
        self.setting("models.engine", json!("tts"));
    }

    fn engine_dir(&self) -> std::path::PathBuf {
        self.root.path().join("origins").join("engines").join("tts")
    }

    /// Ships one function in the `tts` engine origin.
    pub(crate) fn engine_function(&self, name: &str, source: &str) {
        let dir = self.engine_dir().join("functions");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("{name}.lua")), source).unwrap();
    }

    fn speech_reply(audio: &[u8]) -> String {
        json!({
            "ok": true,
            "audio": base64::engine::general_purpose::STANDARD.encode(audio),
            "format": "wav",
        })
        .to_string()
            + "\n"
    }

    /// Makes every `speak` answer this audio.
    pub(crate) fn speak_audio(&self, audio: &[u8]) {
        std::fs::write(
            self.engine_dir().join("speak_last.json"),
            Rig::speech_reply(audio),
        )
        .unwrap();
    }

    /// Makes the next `speak` answers these audios, then the last one again.
    pub(crate) fn speak_takes(&self, audios: &[&[u8]]) {
        let dir = self.engine_dir();
        for name in std::fs::read_dir(&dir).unwrap().flatten() {
            let name = name.file_name().to_string_lossy().to_string();
            if name.starts_with("speak_") && name != "speak_last.json" {
                let _ = std::fs::remove_file(dir.join(name));
            }
        }
        let _ = std::fs::remove_file(dir.join("speak_count"));
        for (at, audio) in audios.iter().enumerate() {
            std::fs::write(
                dir.join(format!("speak_{}.json", at + 1)),
                Rig::speech_reply(audio),
            )
            .unwrap();
        }
        if let Some(last) = audios.last() {
            self.speak_audio(last);
        }
    }

    /// Every request the engine driver answered, in order.
    pub(crate) fn engine_requests(&self) -> Vec<Value> {
        let path = self.engine_dir().join("requests.jsonl");
        let Ok(text) = std::fs::read_to_string(path) else {
            return Vec::new();
        };
        text.lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect()
    }

    /// How many `speak` requests the engine driver answered.
    pub(crate) fn engine_speaks(&self) -> usize {
        self.engine_requests()
            .iter()
            .filter(|request| request["op"] == "speak")
            .count()
    }

    /// Ships a voice pack origin; returns its folder so a test can add clips.
    pub(crate) fn voice_pack(&self, name: &str, source: &str) -> std::path::PathBuf {
        let dir = self.root.path().join("origins").join("voices").join(name);
        std::fs::create_dir_all(dir.join("clips")).unwrap();
        std::fs::write(dir.join("manifest.lua"), source).unwrap();
        dir
    }

    /// Ships a crawler named `tiny` whose files are written under the package,
    /// and lets it reach the local server.
    pub(crate) fn crawler(&self, files: &[(&str, &str)]) {
        let dir = self
            .root
            .path()
            .join("library")
            .join("scripts")
            .join("tiny")
            .join("1.0.0");
        for (path, source) in files {
            let at = dir.join(path);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, allow_private(source)).unwrap();
        }
    }

    /// Names the crawler and the site, so the crawl steps can run.
    pub(crate) fn crawl_to(&self, site: &str) {
        self.setting(
            "crawl",
            json!({ "crawler": "tiny", "site": site, "params": {} }),
        );
    }

    /// Copies the repository's `storya` script package into the rig's
    /// library and lets it reach the local server.
    pub(crate) fn storya(&self, site: &str) {
        let dir = self
            .root
            .path()
            .join("library")
            .join("scripts")
            .join("storya")
            .join("1.0.0");
        copy(&shipped("storya"), &dir);
        let script = dir.join("functions").join("discover.lua");
        let text = std::fs::read_to_string(&script).unwrap();
        let patched = allow_private(&text);
        assert!(patched.contains("allow_private = true"), "{text}");
        std::fs::write(&script, patched).unwrap();
        self.setting(
            "crawl",
            json!({ "crawler": "storya", "site": site, "params": {} }),
        );
    }

    pub(crate) fn open(&self) -> (Workspace, Chain) {
        let library = self.root.path().join("library");
        let (ws, mut chain) = schedule::open(self.root.path(), &library, "mybook").unwrap();
        self.inject(&mut chain);
        (ws, chain)
    }

    /// Passes the rig's provider, vocabulary and sound fixtures into the
    /// chain, over the origins it loaded from disk.
    fn inject(&self, chain: &mut Chain) {
        if let Some((lua, base)) = self.provider.borrow().as_ref() {
            chain.set_provider(load_provider(lua, base).unwrap());
        }
        if let Some((language, source)) = self.vocab.borrow().as_ref() {
            let vm = Vm::new(Limits::default()).unwrap();
            crate::host::globals(&vm).unwrap();
            let chunk = vm.load("vocab.lua", source).unwrap();
            let Some(LuaValue::Table(module)) = vm.call(&chunk, vec![]).unwrap() else {
                panic!("vocab.lua returns a table");
            };
            let data = crate::script::lua_data(&LuaValue::Table(module.clone()))
                .unwrap()
                .unwrap_or_else(|| json!({}));
            let mut profiles = Vec::new();
            if let Some(LuaValue::Table(list)) = crate::script::get(&module, "anonymous").unwrap() {
                for item in list.sequence_values::<LuaValue>() {
                    if let LuaValue::String(name) = item.unwrap() {
                        profiles.push(name.to_string_lossy());
                    }
                }
            }
            let normalize = match crate::script::get(&module, "normalize").unwrap() {
                Some(LuaValue::Function(f)) => Some(f),
                _ => None,
            };
            let data_hash = crate::keys::sha256(&serde_json::to_vec(&data).unwrap());
            let code = crate::tokens::hash(source).unwrap();
            let key = crate::keys::KeyBuilder::new()
                .text("AdapterVocabulary")
                .text(language)
                .field(data_hash.as_bytes())
                .field(code.as_bytes())
                .finish();
            chain.set_vocab(data, profiles, normalize.map(|f| (Rc::new(vm), f)), key);
        }
        let packs = self.packs.borrow().clone();
        if !packs.is_empty() {
            let mut pools = crate::sounds::SoundPools::default();
            for name in packs {
                let dir = self.root.path().join("origins").join("packs").join(name);
                let root = dir.join("assets");
                let path = root.join("sounds.lua");
                if !root.is_dir() {
                    continue;
                }
                pools.add_root(root);
                if !path.is_file() {
                    continue;
                }
                let vm = Vm::new(Limits::default()).unwrap();
                crate::host::globals(&vm).unwrap();
                let source = std::fs::read_to_string(&path).unwrap();
                let chunk = vm.load("sounds.lua", &source).unwrap();
                let value = vm.call(&chunk, vec![]).unwrap().unwrap();
                let json = vm.from_lua(&value).unwrap();
                for (index, item) in json.as_array().unwrap().iter().enumerate() {
                    let entry = crate::sounds::parse_entry(index + 1, item).unwrap();
                    pools.add(entry);
                }
            }
            chain.set_sounds(pools);
        }
    }

    /// Applies a cast edit with the rig's injected engine.
    pub(crate) fn cast_edit(
        &self,
        action: &str,
        payload: Value,
    ) -> anyhow::Result<crate::ops::OpResult> {
        let (mut ws, chain) = self.open();
        let engine = chain.engine().expect("cast edit needs an engine");
        let op = crate::ops::Op::Edit {
            workspace: "mybook".to_owned(),
            target: crate::ops::Target::Cast,
            action: action.to_owned(),
            payload: payload.clone(),
        };
        crate::ops::cast_edit_with(&mut ws, &op, action, &payload, false, engine)
    }

    pub(crate) fn plan(&self) -> Plan {
        let (ws, chain) = self.open();
        schedule::plan(&ws, &chain, None, None, StepId::MergeMix).unwrap()
    }

    pub(crate) fn go(&self) -> Report {
        let (mut ws, chain) = self.open();
        let plan = schedule::plan(&ws, &chain, None, None, StepId::MergeMix).unwrap();
        schedule::go(&mut ws, &chain, &plan).unwrap()
    }

    pub(crate) fn events(&self) -> Vec<LogEvent> {
        let (ws, _) = self.open();
        ws.ledger().events().to_vec()
    }
}

/// A silent WAV of `seconds`, as the engine fixture speaks it.
pub(crate) fn fixture_wav(seconds: f64) -> Vec<u8> {
    let rate = 1000u32;
    let samples = (seconds * rate as f64).round() as usize;
    let data_len = samples * 2;
    let mut out = Vec::with_capacity(44 + data_len);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&((36 + data_len) as u32).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(data_len as u32).to_le_bytes());
    out.resize(44 + data_len, 0);
    out
}

/// A chain with the repository's core package and an empty workspace.
pub(crate) fn core_chain() -> Chain {
    let root = tempfile::tempdir().unwrap();
    let core = root
        .path()
        .join("library")
        .join("scripts")
        .join("core")
        .join("1.0.0");
    copy(&shipped("core"), &core);
    let workspace = root.path().join("workspaces").join("book");
    std::fs::create_dir_all(workspace.join("functions")).unwrap();
    let library = crate::library::Library::open(&root.path().join("library"));
    Chain::resolve(&library, &workspace, None, &json!([]), &json!({})).unwrap()
}

/// Parses a provider manifest the way the test fixtures supply it.
pub(crate) fn load_provider(lua: &str, base: &str) -> anyhow::Result<Provider> {
    let vm = Vm::new(Limits::default()).unwrap();
    crate::host::globals(&vm).unwrap();
    let source = lua.replace("__BASE__", base);
    let chunk = vm.load("model.lua", &source).unwrap();
    let value = vm.call(&chunk, vec![]).unwrap().unwrap();
    let json = vm.from_lua(&value).unwrap();
    Provider::from_json(json)
}

fn allow_private(source: &str) -> String {
    source.replacen("return {", "return { allow_private = true,", 1)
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

/// A shipped script package of the repository, found by walking up from the
/// crate: `library/scripts/<name>/<version>/`.
pub(crate) fn shipped(name: &str) -> std::path::PathBuf {
    use std::path::{Path, PathBuf};
    fn find(dir: &Path, name: &str, left: usize) -> PathBuf {
        let root = dir.join("library").join("scripts").join(name);
        if let Ok(entries) = std::fs::read_dir(&root) {
            let mut versions: Vec<PathBuf> = entries
                .filter_map(|entry| entry.ok().map(|e| e.path()))
                .filter(|path| path.is_dir())
                .collect();
            versions.sort();
            if let Some(version) = versions.pop() {
                return version;
            }
        }
        assert!(left > 0, "no library/scripts/{name} above this crate");
        find(dir.parent().unwrap(), name, left - 1)
    }
    find(Path::new(env!("CARGO_MANIFEST_DIR")), name, 6)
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
