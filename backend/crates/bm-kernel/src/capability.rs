//! What a worker can run: probed tools and the TTS engines installed under
//! `<origins>/engines`.

use std::path::Path;

use serde_json::Value;

const WEIGHTS: [&str; 5] = ["onnx", "bin", "safetensors", "pt", "pth"];

/// Tool names found on this machine: `ffmpeg`, `sox`, and `bm-tts`.
pub fn probe_tools() -> Vec<String> {
    probe_tools_in(None)
}

fn probe_tools_in(root: Option<&Path>) -> Vec<String> {
    let mut found = Vec::new();
    for (bin, flag) in [("ffmpeg", "-version"), ("sox", "--version")] {
        if crate::mix::probe_tool(bin, flag) {
            found.push(bin.to_owned());
        }
    }
    if match root {
        Some(root) => bm_tts_available_in(Some(root)),
        None => bm_tts_available(),
    } {
        found.push("bm-tts".to_owned());
    }
    found
}

/// Locates `bm-tts` the same way the ONNX runtime does.
pub fn bm_tts_available() -> bool {
    bm_tts_available_in(None)
}

/// Whether `bm-tts` is reachable from a worker rooted at `root`.
pub fn bm_tts_available_in(root: Option<&Path>) -> bool {
    if let Ok(explicit) = std::env::var("BM_TTS_BIN") {
        if !explicit.is_empty() && Path::new(&explicit).exists() {
            return true;
        }
    }
    if let Some(root) = root {
        if root.join(".bm/bin/bm-tts").exists() {
            return true;
        }
    }
    if Path::new(".bm/bin/bm-tts").exists() {
        return true;
    }
    if let Some(home) = std::env::var_os("BM_HOME") {
        if !home.is_empty() && Path::new(&home).join(".bm/bin/bm-tts").exists() {
            return true;
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        if !home.is_empty()
            && Path::new(&home).join(".storycast/.bm/bin/bm-tts").exists()
        {
            return true;
        }
    }
    crate::mix::resolve_bin("bm-tts").is_file()
}

/// Every engine under `<origins>/engines` that has model weights installed.
pub fn probe_engines(origins: &Path) -> Vec<String> {
    probe_engines_for(origins, true)
}

/// Engines with weights; ONNX engines are withheld when the runtime is absent.
/// Emits `tts:<engine>` plus `tts:<engine>@<precision>` for each runnable precision.
pub fn probe_engines_for(origins: &Path, has_bm_tts: bool) -> Vec<String> {
    let dir = origins.join("engines");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut engines: Vec<String> = Vec::new();
    for entry in entries.filter_map(|e| e.ok()) {
        let path = entry.path();
        if !path.is_dir() || !has_weights(&path) || !engine_runnable(&path, has_bm_tts) {
            continue;
        }
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        engines.push(format!("tts:{name}"));
        if let Ok(Value::Object(obj)) = crate::engine::manifest(&path.join("model.lua")) {
            if let Ok(backends) = crate::engine::parse_backends(&obj) {
                let mut seen = std::collections::BTreeSet::new();
                for b in &backends {
                    if crate::engine::backend_runnable(b, &path, has_bm_tts) {
                        let prec = b.precision_id();
                        if prec != "default" && seen.insert(prec.to_owned()) {
                            engines.push(format!("tts:{name}@{prec}"));
                        }
                    }
                }
            }
        }
    }
    engines.sort();
    engines.dedup();
    engines
}

fn engine_runnable(dir: &Path, has_bm_tts: bool) -> bool {
    let manifest_path = dir.join("model.lua");
    if !manifest_path.is_file() {
        return true;
    }
    if let Ok(Value::Object(obj)) = crate::engine::manifest(&manifest_path) {
        if let Ok(backends) = crate::engine::parse_backends(&obj) {
            return backends
                .iter()
                .any(|b| crate::engine::backend_runnable(b, dir, has_bm_tts));
        }
    }
    // Fallback when manifest cannot be parsed.
    has_bm_tts || !requires_onnx_runtime(dir)
}

fn requires_onnx_runtime(dir: &Path) -> bool {
    std::fs::read_to_string(dir.join("model.lua"))
        .ok()
        .is_some_and(|text| text_indicates_onnx(&text))
}

fn text_indicates_onnx(text: &str) -> bool {
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    compact.contains("kind=\"onnx\"") || compact.contains("kind='onnx'")
}

fn has_weights(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.filter_map(|entry| entry.ok()) {
        let path = entry.path();
        if path.is_dir() {
            if entry.file_name() == "runtime" || entry.file_name() == "voices" {
                continue;
            }
            if has_weights(&path) {
                return true;
            }
        } else if path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| WEIGHTS.contains(&ext.to_ascii_lowercase().as_str()))
        {
            return true;
        }
    }
    false
}

/// Everything a worker advertises beyond its `--runtime` flags.
pub fn detect(origins: &Path, disabled: &[String]) -> Vec<String> {
    let root = origins.parent();
    let has_bm_tts = bm_tts_available_in(root);
    let mut caps = probe_tools_in(root);
    let engines = probe_engines_for(origins, has_bm_tts);
    let backends = probe_selected_backends(origins, has_bm_tts);
    caps.extend(engines);
    caps.extend(backends);
    caps.retain(|cap| {
        !disabled.iter().any(|off| {
            cap == off
                || cap
                    .strip_prefix(off.as_str())
                    .is_some_and(|rest| rest.starts_with('@'))
        })
    });
    caps
}

/// Reports the chosen backend per runnable engine as `backend:<engine>=<id>`.
pub fn probe_selected_backends(origins: &Path, has_bm_tts: bool) -> Vec<String> {
    let dir = origins.join("engines");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.filter_map(|e| e.ok()) {
        let path = entry.path();
        if !path.is_dir() || !has_weights(&path) || !engine_runnable(&path, has_bm_tts) {
            continue;
        }
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let manifest_path = path.join("model.lua");
        let Ok(Value::Object(obj)) = crate::engine::manifest(&manifest_path) else {
            continue;
        };
        let Ok(backends) = crate::engine::parse_backends(&obj) else {
            continue;
        };
        if let Ok(picked) = crate::engine::select_backend(&name, &backends, &path, None, has_bm_tts)
        {
            out.push(format!("backend:{name}={}", picked.backend_id()));
        }
    }
    out.sort();
    out
}

#[cfg(test)]
mod tests;
