//! Per-step wired configuration extraction (LLM route, TTS engine, crawl, cast, mix settings).

use super::*;
use serde_json::Value;

/// Extracts the concrete settings relevant to a single pipeline step.
pub(super) fn step_config_rows(step: &str, settings: &Value) -> Vec<(String, String)> {
    let mut rows = Vec::new();
    match step {
        "crawl.discover" | "crawl.fetch" => {
            if let Some(c) = str_at(settings, &["crawl", "crawler"]) {
                rows.push(("Crawler".to_owned(), c));
            }
            if let Some(site) = str_at(settings, &["crawl", "site"]) {
                rows.push(("Site".to_owned(), truncate_str(&site, 42)));
            }
            if let Some(ahead) = settings.pointer("/crawl/max_ahead").and_then(Value::as_u64) {
                rows.push((
                    "Max ahead".to_owned(),
                    if ahead == 0 {
                        "unlimited".to_owned()
                    } else {
                        ahead.to_string()
                    },
                ));
            }
        }
        "crawl.extract" | "crawl.clean" => {
            if let Some(c) = str_at(settings, &["crawl", "crawler"]) {
                rows.push(("Crawler".to_owned(), c));
            }
            if let Some(src) = str_at(settings, &["language", "source"]) {
                rows.push(("Source lang".to_owned(), src));
            }
            if let Some(adapters) = str_list_summary(settings.pointer("/language/adapter"), 3) {
                rows.push(("Adapters".to_owned(), adapters));
            }
        }
        "digest.translate"
        | "digest.repair"
        | "digest.judge"
        | "digest.bible"
        | "digest.attribution"
        | "digest.staging"
        | "digest.sound" => {
            push_llm_route_rows(&mut rows, step, settings);
            if let Some(asks) = step_budget_asks(settings, step) {
                rows.push(("Max asks".to_owned(), format!("{asks} per unit")));
            }
            match step {
                "digest.translate" => {
                    let src = str_at(settings, &["language", "source"]).unwrap_or_default();
                    let tgt = str_at(settings, &["language", "target"]).unwrap_or_default();
                    if !src.is_empty() || !tgt.is_empty() {
                        rows.push(("Language".to_owned(), format!("{src} → {tgt}")));
                    }
                }
                "digest.judge" => {
                    let on = settings
                        .pointer("/features/judge")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    rows.push((
                        "Judge".to_owned(),
                        if on { "enabled" } else { "off" }.to_owned(),
                    ));
                }
                "digest.bible" => {
                    if let Some(n) = settings
                        .pointer("/digest/progress_chapters")
                        .and_then(Value::as_u64)
                    {
                        rows.push(("Progress window".to_owned(), format!("{n} chapters")));
                    }
                }
                "digest.sound" => {
                    let on = settings
                        .pointer("/features/sound")
                        .and_then(Value::as_bool)
                        .unwrap_or(true);
                    rows.push((
                        "Sound cues".to_owned(),
                        if on { "enabled" } else { "off" }.to_owned(),
                    ));
                    if let Some(packs) = str_list_summary(settings.pointer("/sound/packs"), 3) {
                        rows.push(("Sound packs".to_owned(), packs));
                    }
                }
                _ => {}
            }
        }
        "digest.prepare" => {
            if let Some(pc) = settings.pointer("/digest/part_chars") {
                rows.push(("Part chars".to_owned(), compact_scalar(pc)));
            }
            if let Some(win) = settings.pointer("/context/window") {
                rows.push(("Context window".to_owned(), compact_scalar(win)));
            }
        }
        "digest.assemble" => {
            if let Some(ann) = settings
                .pointer("/book/announce_title")
                .and_then(Value::as_bool)
            {
                rows.push((
                    "Announce title".to_owned(),
                    if ann { "yes" } else { "no" }.to_owned(),
                ));
            }
            if let Some(adapters) = str_list_summary(settings.pointer("/language/adapter"), 3) {
                rows.push(("Adapters".to_owned(), adapters));
            }
        }
        "render.cast" => {
            if let Some(packs) = str_list_summary(settings.pointer("/casting/voice_packs"), 4) {
                rows.push(("Voice packs".to_owned(), packs));
            }
            if let Some(mode) = str_at(settings, &["casting", "anonymous", "mode"]) {
                let per = settings
                    .pointer("/casting/anonymous/voices_per_profile")
                    .and_then(Value::as_u64)
                    .map(|n| format!(" ({n}/profile)"))
                    .unwrap_or_default();
                rows.push(("Anonymous".to_owned(), format!("{mode}{per}")));
            }
        }
        "render.lines" => {
            if let Some(eng) = engine_summary(settings) {
                rows.push(("TTS engine".to_owned(), eng));
            }
            if let Some(ann) = settings
                .pointer("/book/announce_title")
                .and_then(Value::as_bool)
            {
                rows.push((
                    "Announce title".to_owned(),
                    if ann { "yes" } else { "no" }.to_owned(),
                ));
            }
        }
        "render.speak" => {
            if let Some(eng) = engine_summary(settings) {
                rows.push(("TTS engine".to_owned(), eng));
            }
            if let Some(asks) = step_budget_asks(settings, step) {
                rows.push(("Max asks".to_owned(), format!("{asks} per take")));
            }
            if let Some(packs) = str_list_summary(settings.pointer("/casting/voice_packs"), 4) {
                rows.push(("Voice packs".to_owned(), packs));
            }
        }
        "render.sound" => {
            let on = settings
                .pointer("/features/sound")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            rows.push((
                "Sound".to_owned(),
                if on { "enabled" } else { "off" }.to_owned(),
            ));
            if let Some(win) = settings
                .pointer("/sound/variety_window")
                .and_then(Value::as_u64)
            {
                rows.push(("Variety window".to_owned(), format!("{win}")));
            }
            if let Some(packs) = str_list_summary(settings.pointer("/sound/packs"), 3) {
                rows.push(("Sound packs".to_owned(), packs));
            }
        }
        "merge.mix" => {
            let loud = settings.pointer("/mix/loudness").and_then(Value::as_f64);
            let peak = settings.pointer("/mix/peak_db").and_then(Value::as_f64);
            let speed = settings.pointer("/mix/speed").and_then(Value::as_f64);
            let mut master = Vec::new();
            if let Some(l) = loud {
                master.push(format!("{l:.0} LUFS"));
            }
            if let Some(p) = peak {
                master.push(format!("peak {p:.1} dB"));
            }
            if let Some(s) = speed {
                master.push(format!("{s:.2}×"));
            }
            if !master.is_empty() {
                rows.push(("Mastering".to_owned(), master.join(" · ")));
            }
            if let Some(lv) = settings.pointer("/mix/levels").and_then(Value::as_object) {
                let parts: Vec<String> = ["speech", "bed", "hit", "music"]
                    .iter()
                    .filter_map(|k| lv.get(*k).and_then(Value::as_f64).map(|v| format!("{k} {v}")))
                    .collect();
                if !parts.is_empty() {
                    rows.push(("Levels".to_owned(), parts.join(" · ")));
                }
            }
            if let Some(duck) = settings.pointer("/mix/duck").and_then(Value::as_object) {
                let ratio = duck.get("ratio").and_then(Value::as_f64);
                let thr = duck.get("threshold").and_then(Value::as_f64);
                if let (Some(r), Some(t)) = (ratio, thr) {
                    rows.push(("Ducking".to_owned(), format!("{r:.1}:1 @ {t}")));
                }
            }
            if let Some(gap) = settings
                .pointer("/mix/pauses/line_gap_s")
                .and_then(Value::as_f64)
            {
                let beats = settings
                    .pointer("/mix/pauses/max_beats_per_chapter")
                    .and_then(Value::as_u64)
                    .map(|b| format!(" · max {b} beats"))
                    .unwrap_or_default();
                rows.push(("Pauses".to_owned(), format!("gap {gap}s{beats}")));
            }
            if let Some(tpl) = str_at(settings, &["book", "output_template"]) {
                rows.push(("Output".to_owned(), truncate_str(&tpl, 36)));
            }
        }
        _ => {}
    }
    rows
}

pub(super) fn render_step_config_section(step: &str, settings: &Value) -> Option<AnyElement> {
    let rows = step_config_rows(step, settings);
    if rows.is_empty() {
        return None;
    }
    let mut list = div()
        .p(px(7.0))
        .rounded(px(6.0))
        .bg(theme::bg_surface())
        .border_1()
        .border_color(theme::border())
        .flex()
        .flex_col()
        .gap(px(3.5));
    for (k, v) in rows {
        list = list.child(
            div()
                .flex()
                .items_baseline()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(9.5))
                        .text_color(theme::text_muted())
                        .child(k),
                )
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(px(10.0))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme::text_primary())
                        .child(v),
                ),
        );
    }
    Some(
        div()
            .flex()
            .flex_col()
            .gap(px(3.0))
            .child(
                div()
                    .text_size(px(9.5))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme::text_muted())
                    .child("WIRED CONFIG"),
            )
            .child(list)
            .into_any_element(),
    )
}

fn push_llm_route_rows(rows: &mut Vec<(String, String)>, step: &str, settings: &Value) {
    let step_cfg = settings
        .pointer("/models/steps")
        .and_then(Value::as_object)
        .and_then(|m| m.get(step));
    let override_model = step_cfg.and_then(|c| c.get("model")).and_then(format_model_ref);
    let fallback_model = step_cfg
        .and_then(|c| c.get("fallback"))
        .and_then(format_model_ref);
    let default_model = settings
        .pointer("/models/default")
        .and_then(format_model_ref)
        .or_else(|| str_at(settings, &["models", "llm"]));

    if let Some(ov) = override_model {
        rows.push(("LLM (override)".to_owned(), ov));
        if let Some(fb) = fallback_model {
            rows.push(("Fallback".to_owned(), fb));
        } else if let Some(def) = default_model {
            rows.push(("Fallback (default)".to_owned(), def));
        }
    } else if let Some(def) = default_model {
        rows.push(("LLM (default)".to_owned(), def));
    }
}

fn format_model_ref(v: &Value) -> Option<String> {
    let obj = v.as_object()?;
    let provider = obj.get("provider")?.as_str()?.trim();
    let model = obj.get("model")?.as_str()?.trim();
    if provider.is_empty() || model.is_empty() {
        return None;
    }
    Some(format!("{provider} / {model}"))
}

fn engine_summary(settings: &Value) -> Option<String> {
    match settings.pointer("/models/engine")? {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_owned()),
        Value::Array(arr) => {
            let names: Vec<&str> = arr.iter().filter_map(Value::as_str).collect();
            if names.is_empty() {
                None
            } else {
                Some(names.join(", "))
            }
        }
        _ => None,
    }
}

fn step_budget_asks(settings: &Value, step: &str) -> Option<u64> {
    settings
        .pointer("/budget/asks")
        .and_then(Value::as_array)?
        .iter()
        .find(|item| item.get("step").and_then(Value::as_str) == Some(step))
        .and_then(|item| item.get("asks").and_then(Value::as_u64))
}

fn str_at(settings: &Value, path: &[&str]) -> Option<String> {
    let mut cur = settings;
    for seg in path {
        cur = cur.get(*seg)?;
    }
    cur.as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn str_list_summary(val: Option<&Value>, max_show: usize) -> Option<String> {
    let arr = val?.as_array()?;
    let items: Vec<&str> = arr.iter().filter_map(Value::as_str).collect();
    if items.is_empty() {
        return None;
    }
    if items.len() <= max_show {
        Some(items.join(", "))
    } else {
        Some(format!(
            "{} +{} more",
            items[..max_show].join(", "),
            items.len() - max_show
        ))
    }
}

fn compact_scalar(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => v.to_string(),
    }
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_owned()
    } else {
        let cut: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        format!("{cut}…")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn resolves_per_step_llm_tts_and_mix_config() {
        let settings = json!({
            "models": {
                "default": { "provider": "gemini-proxy", "model": "gemini-3.5-flash-lite" },
                "engine": "chatterbox",
                "steps": {
                    "digest.attribution": {
                        "model": { "provider": "openrouter", "model": "particle-1:free" },
                        "fallback": null
                    }
                }
            },
            "mix": {
                "loudness": -16,
                "peak_db": -1.5,
                "speed": 1.0,
                "levels": { "speech": 1.0, "music": 0.06 },
                "duck": { "ratio": 6.0, "threshold": 0.02 }
            }
        });

        let attr = step_config_rows("digest.attribution", &settings);
        assert!(attr.iter().any(|(k, v)| k == "LLM (override)" && v == "openrouter / particle-1:free"));
        assert!(attr.iter().any(|(k, v)| k == "Fallback (default)" && v == "gemini-proxy / gemini-3.5-flash-lite"));

        let repair = step_config_rows("digest.repair", &settings);
        assert!(repair.iter().any(|(k, v)| k == "LLM (default)" && v == "gemini-proxy / gemini-3.5-flash-lite"));

        let speak = step_config_rows("render.speak", &settings);
        assert!(speak.iter().any(|(k, v)| k == "TTS engine" && v == "chatterbox"));

        let mix = step_config_rows("merge.mix", &settings);
        assert!(mix.iter().any(|(k, v)| k == "Mastering" && v.contains("-16 LUFS")));
        assert!(mix.iter().any(|(k, v)| k == "Ducking" && v == "6.0:1 @ 0.02"));
    }
}
