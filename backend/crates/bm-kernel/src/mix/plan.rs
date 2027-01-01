use std::cell::RefCell;
use std::rc::Rc;

use serde::Deserialize;
use serde_json::{json, Value};

use crate::chain::Chain;
use crate::contracts::{CueKind, CueSheet};
use crate::ids::ChapterId;
use crate::keys::Hash32;
use crate::lua::{Context, Said};
use crate::steps::StepId;
use crate::workspace::Workspace;

fn default_one() -> f64 {
    1.0
}

fn default_true() -> bool {
    true
}

fn default_loudness() -> f64 {
    -16.0
}

fn default_peak_db() -> f64 {
    -1.5
}

fn default_duck_threshold() -> f64 {
    0.02
}

fn default_duck_ratio() -> f64 {
    6.0
}

fn default_duck_attack_ms() -> u32 {
    20
}

fn default_duck_release_ms() -> u32 {
    400
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct DuckConfig {
    #[serde(default = "default_duck_threshold")]
    pub threshold: f64,
    #[serde(default = "default_duck_ratio")]
    pub ratio: f64,
    #[serde(default = "default_duck_attack_ms")]
    pub attack_ms: u32,
    #[serde(default = "default_duck_release_ms")]
    pub release_ms: u32,
    #[serde(default)]
    pub head_key: f64,
}

impl Default for DuckConfig {
    fn default() -> Self {
        Self {
            threshold: default_duck_threshold(),
            ratio: default_duck_ratio(),
            attack_ms: default_duck_attack_ms(),
            release_ms: default_duck_release_ms(),
            head_key: 0.0,
        }
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct SpeechSlice {
    pub hash: Hash32,
    #[serde(default)]
    #[allow(dead_code)]
    pub chain: String,
    #[serde(default)]
    pub sox: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    pub tail_s: f64,
    #[serde(default)]
    pub start: f64,
    #[serde(default)]
    pub dur: f64,
    #[serde(default)]
    pub fade_in: f64,
    #[serde(default)]
    pub fade_out: f64,
    #[serde(default = "default_one")]
    pub speed: f64,
    #[serde(default)]
    pub ffmpeg_fx: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct CueSlice {
    pub track: CueKind,
    pub hash: Hash32,
    #[serde(default)]
    #[allow(dead_code)]
    pub graph: String,
    #[serde(default)]
    pub start: f64,
    #[serde(default)]
    pub dur: f64,
    #[serde(default)]
    pub fade_in: f64,
    #[serde(default)]
    pub fade_out: f64,
    #[serde(default = "default_true")]
    pub looped: bool,
    #[serde(default = "default_one")]
    pub base_gain: f64,
    #[serde(default)]
    pub tail_from: Option<f64>,
    #[serde(default = "default_one")]
    pub tail_gain: f64,
    #[serde(default)]
    pub pauses: Vec<(f64, f64)>,
    #[serde(default = "default_one")]
    pub pause_gain: f64,
    #[serde(default)]
    pub ramp_s: f64,
    #[serde(default)]
    pub loop_xfade_s: f64,
    #[serde(default)]
    pub oneshot_out_s: f64,
}

#[derive(Debug, Deserialize)]
pub(crate) struct MixPlan {
    pub chapter: ChapterId,
    pub total: f64,
    pub sheet: CueSheet,
    pub speech: Vec<SpeechSlice>,
    pub cues: Vec<CueSlice>,
    #[serde(default)]
    #[allow(dead_code)]
    pub voice: String,
    #[serde(default)]
    #[allow(dead_code)]
    pub bed: String,
    #[serde(default)]
    #[allow(dead_code)]
    pub music: String,
    #[serde(default)]
    #[allow(dead_code)]
    pub hit: String,
    #[serde(default)]
    #[allow(dead_code)]
    pub graph: String,
    #[serde(default)]
    pub title_end: Option<f64>,
    #[serde(default)]
    pub duck: DuckConfig,
    #[serde(default = "default_loudness")]
    pub loudness: f64,
    #[serde(default = "default_peak_db")]
    pub peak_db: f64,
}

#[derive(Debug, Deserialize)]
struct PlanError {
    code: String,
    why: String,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum ProgramOutput {
    Refused { error: PlanError },
    Ready { plan: Box<MixPlan> },
}

pub(crate) enum PlanOutcome {
    Plan(Box<MixPlan>),
    Refused { code: String, why: String },
}

pub(crate) fn decode(raw: &Value) -> Result<PlanOutcome, serde_json::Error> {
    let output: ProgramOutput = serde_json::from_value(raw.clone())?;
    Ok(match output {
        ProgramOutput::Refused { error } => PlanOutcome::Refused {
            code: error.code,
            why: error.why,
        },
        ProgramOutput::Ready { plan } => PlanOutcome::Plan(plan),
    })
}

fn run_program(ws: &Workspace, chain: &Chain, input: &Value) -> Result<Value, String> {
    let script = chain
        .program(StepId::MergeMix)
        .ok_or_else(|| "merge.mix has no program".to_owned())?;
    let program = script
        .parts
        .program
        .as_ref()
        .ok_or_else(|| "merge.mix has no program".to_owned())?;
    let chapter = input
        .get("Script")
        .and_then(|script| script.get("chapter"))
        .and_then(Value::as_str)
        .ok_or_else(|| "merge.mix has no Script".to_owned())?;
    let vm = chain.vm(script);
    let said: Rc<RefCell<Said>> = Rc::new(RefCell::new(Said::default()));
    let settings = ws.settings().to_json();
    let vocab = chain.vocab_for_call();
    let model = json!({});
    let unit = format!("chapter {chapter}");
    let ctx = vm
        .context(
            &Context {
                stage: StepId::MergeMix.stage().name(),
                step: StepId::MergeMix.name(),
                scope: "chapter",
                unit: &unit,
                part: None,
                attempt: 1,
                params: &script.params,
                input,
                artifacts: input,
                model: &model,
                book: &Value::Null,
                vocab: &vocab,
                settings: &settings,
                feedback: &[],
                jumps: &Value::Array(Vec::new()),
                seed: 0,
            },
            &said,
        )
        .map_err(|e| e.to_string())?;
    let table = match ctx {
        mlua::Value::Table(table) => table,
        _ => return Err("merge.mix context is not a table".to_owned()),
    };
    let net = crate::host::Net::new(
        ws.store().clone(),
        chain.allow_private(),
        crate::host::delay(),
    )
    .map_err(|e| e.to_string())?;
    let net = Rc::new(RefCell::new(net));
    crate::host::on_ctx(vm, &table, script, net, ws.store().clone()).map_err(|e| e.to_string())?;
    let back = vm
        .call(
            program,
            vec![
                mlua::Value::Table(table),
                vm.to_lua(input).map_err(|e| e.to_string())?,
            ],
        )
        .map_err(|e| e.to_string())?;
    match back {
        Some(value) => vm.from_lua(&value).map_err(|e| e.to_string()),
        None => Err("merge.mix program returned nothing".to_owned()),
    }
}

/// Runs the core `merge.mix` program on the step input.
pub(crate) fn plan(ws: &Workspace, chain: &Chain, input: &Value) -> Result<MixPlan, String> {
    let raw = run_program(ws, chain, input)?;
    match decode(&raw).map_err(|e| e.to_string())? {
        PlanOutcome::Plan(plan) => Ok(*plan),
        PlanOutcome::Refused { why, .. } => Err(why),
    }
}

#[cfg(test)]
pub(super) fn raw_plan(ws: &Workspace, chain: &Chain, input: &Value) -> Result<Value, String> {
    let raw = run_program(ws, chain, input)?;
    raw.get("plan")
        .cloned()
        .ok_or_else(|| "merge.mix program returned no plan".to_owned())
}
