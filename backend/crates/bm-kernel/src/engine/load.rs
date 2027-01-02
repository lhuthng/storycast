//! Loads the configured engine and its accepted voice packs.

use std::path::Path;

use anyhow::Result;

use super::Engine;
use crate::lua::Vm;
use crate::settings::Settings;

pub(crate) fn load_engine(
    origins: &Path,
    settings: &Settings,
    workspace_dir: &Path,
    voices: bool,
) -> Result<Option<Engine>> {
    let Some(origin) = crate::origins::engine(origins, settings)? else {
        return Ok(None);
    };
    let json = super::manifest(&origin.manifest)?;
    let secrets = crate::secrets::Secrets::open(workspace_dir)?;
    let precision = settings
        .get("speak")
        .and_then(|v| v.get("precision"))
        .and_then(serde_json::Value::as_str);
    let mut engine = Engine::load_with_precision(json, &origin.dir, &secrets, precision)?;
    if voices {
        for pack in crate::origins::voice_packs(origins, settings)? {
            let vm = Vm::new(crate::lua::Limits::default())?;
            crate::host::globals(&vm)?;
            let voices = super::voice_pack::load(&pack.dir, &pack.manifest, &vm)?;
            engine.add_voice_pack(voices)?;
        }
    }
    Ok(Some(engine))
}
