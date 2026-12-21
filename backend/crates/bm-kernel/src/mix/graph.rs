use super::*;

use crate::mix::settings::{Duck, Fades};

/// The gain expression for a music run: lifts at each beat and comes back.
pub(crate) fn music_expr(base: f64, lift: f64, ramp: f64, pauses: &[(f64, f64)]) -> String {
    let mut expr = format!("{base:.6}");
    let d = lift - base;
    if d.abs() < 1e-9 || ramp <= 0.0 {
        return expr;
    }
    for (a, b) in pauses {
        expr.push_str(&format!(
            " + {d:.6}*clip((t-{a:.3})/{ramp:.3},0,1) - {d:.6}*clip((t-{b:.3})/{ramp:.3},0,1)"
        ));
    }
    expr
}

pub(crate) fn music_gain_filter(
    base: f64,
    pause_gain: f64,
    ramp: f64,
    pauses: &[(f64, f64)],
) -> String {
    let expr = music_expr(base, base * pause_gain, ramp, pauses);
    if expr.contains("clip(") {
        format!("volume=volume='{expr}':eval=frame")
    } else {
        format!("volume={expr}")
    }
}

/// How many copies of a clip fill a window, each joined by a crossfade; none
/// when one pass covers it.
pub(crate) fn loop_copies(window: f64, clip: f64, xfade: f64) -> Option<usize> {
    if clip <= 0.0 || window <= clip {
        return None;
    }
    let x = xfade.clamp(0.0, clip / 4.0);
    let step = (clip - x).max(1e-6);
    Some((((window - x) / step).ceil().max(1.0) as usize).max(2))
}

/// One cue clip as a slice of `len` seconds: looped bed or music repeats,
/// a short one-shot fades its own end, and a hit plays once.
pub(crate) fn cue_slice_graph(
    kind: CueKind,
    len: f64,
    clip: f64,
    looped: bool,
    gain: &str,
    fades: &Fades,
) -> String {
    let head = "[0:a]aresample=48000,aformat=sample_rates=48000:channel_layouts=mono";
    let body = format!(
        ",atrim=end={len:.3},apad=whole_dur={len:.3},aformat=sample_rates=48000:channel_layouts=mono[out]"
    );
    if kind != CueKind::Hit && clip < len - 1e-6 {
        if looped {
            if let Some(copies) = loop_copies(len, clip, fades.loop_xfade_s) {
                let x = fades.loop_xfade_s.clamp(0.0, clip / 4.0);
                let ins: String = (0..copies).map(|i| format!("[c{i}]")).collect();
                let mut graph = format!("{head},asplit={copies}{ins}");
                let mut prev = "c0".to_owned();
                for i in 1..copies {
                    let out = format!("o{i}");
                    graph.push_str(&format!(
                        ";[{prev}][c{i}]acrossfade=d={x:.3}:c1=tri:c2=tri[{out}]"
                    ));
                    prev = out;
                }
                return format!("{graph};[{prev}]{gain}{body}");
            }
        } else {
            let fo = fades.oneshot_out_s.clamp(0.0, clip / 2.0);
            let fade = if fo > 0.0 {
                format!(",areverse,afade=t=in:st=0:d={fo:.3},areverse")
            } else {
                String::new()
            };
            return format!(
                "{head},{gain}{fade},apad=whole_dur={len:.3},atrim=end={len:.3},aformat=sample_rates=48000:channel_layouts=mono[out]"
            );
        }
    }
    format!("{head},{gain}{body}")
}

/// The final graph: bed and music ducked under the voice (with the title's
/// key gain), the hits on top, then loudness and the peak ceiling.
pub(crate) fn mix_graph(
    title_end: Option<f64>,
    duck: &Duck,
    loudness: f64,
    peak_db: f64,
) -> String {
    let limit = 10f64.powf(peak_db / 20.0);
    let key = match title_end {
        Some(end) if end > 0.0 && (duck.head_key - 1.0).abs() > 1e-9 => format!(
            "[keyraw]volume=volume='if(lt(t,{end:.3}),{:.4},1)':eval=frame[key];",
            duck.head_key
        ),
        _ => "[keyraw]anull[key];".to_owned(),
    };
    format!(
        "[0:a]asplit=2[vox][keyraw];{key}[1:a][2:a]amix=inputs=2:normalize=0[under];\
         [under][key]sidechaincompress=threshold={}:ratio={}:attack={}:release={}[duck];\
         [vox][duck][3:a]amix=inputs=3:normalize=0[mixed];\
         [mixed]loudnorm=I={loudness}:TP={peak_db}:LRA=11,alimiter=limit={limit:.6}:attack=5:release=100:level=0,\
         aformat=sample_rates=48000:channel_layouts=mono[out]",
        duck.threshold, duck.ratio, duck.attack_ms, duck.release_ms
    )
}
