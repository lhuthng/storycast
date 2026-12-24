//! What a worker can run: probed tools and the TTS engines installed under
//! `<origins>/engines`.

use std::path::Path;

const WEIGHTS: [&str; 5] = ["onnx", "bin", "safetensors", "pt", "pth"];

/// Tool names found on this machine: `ffmpeg`, `sox`, and `bm-tts`.
pub fn probe_tools() -> Vec<String> {
    let mut found = Vec::new();
    for (bin, flag) in [("ffmpeg", "-version"), ("sox", "--version")] {
        if crate::mix::probe_tool(bin, flag) {
            found.push(bin.to_owned());
        }
    }
    if bm_tts_available() {
        found.push("bm-tts".to_owned());
    }
    found
}

/// Locates `bm-tts` the same way the ONNX runtime does.
pub fn bm_tts_available() -> bool {
    if let Ok(explicit) = std::env::var("BM_TTS_BIN") {
        if !explicit.is_empty() && Path::new(&explicit).exists() {
            return true;
        }
    }
    if Path::new(".bm/bin/bm-tts").exists() {
        return true;
    }
    crate::mix::resolve_bin("bm-tts").is_file()
}

/// Every engine under `<origins>/engines` that has model weights installed.
pub fn probe_engines(origins: &Path) -> Vec<String> {
    let dir = origins.join("engines");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut engines: Vec<String> = entries
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.path().is_dir())
        .filter(|entry| has_weights(&entry.path()))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .map(|name| format!("tts:{name}"))
        .collect();
    engines.sort();
    engines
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
    let mut caps = probe_tools();
    caps.extend(probe_engines(origins));
    caps.retain(|cap| !disabled.iter().any(|off| off == cap));
    caps
}

#[cfg(test)]
mod tests;
