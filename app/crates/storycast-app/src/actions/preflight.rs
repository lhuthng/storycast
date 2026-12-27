//! Resource preflight refresh and one-click fix actions.

use super::*;
use bm_protocol::PackKind;

impl StorycastApp {
    /// Re-fetches the preflight report from the active conductor (if any).
    pub(crate) fn fetch_preflight(&mut self) {
        let _ = self.spawn_conductor_task(|client, tx| async move {
            match client.preflight().await {
                Ok(report) => {
                    let _ = tx.send(UiUpdate::PreflightLoaded(report));
                }
                Err(e) => {
                    let _ = tx.send(UiUpdate::Status(
                        StatusTone::Error,
                        format!("Preflight failed: {e:#}"),
                    ));
                }
            }
        });
    }

    pub(crate) fn install_pack_action(
        &mut self,
        kind: PackKind,
        id: String,
        cx: &mut Context<Self>,
    ) {
        let label = id.clone();
        let started = self.spawn_conductor_task(move |client, tx| async move {
            match client.install_pack(kind, &id).await {
                Ok(()) => {
                    let _ = tx.send(UiUpdate::PackInstalled { kind, id });
                }
                Err(e) => {
                    let _ = tx.send(UiUpdate::Status(
                        StatusTone::Error,
                        format!("Install failed: {e:#}"),
                    ));
                }
            }
        });
        if started {
            self.set_status(StatusTone::Working, format!("Installing pack {label}…"));
        } else {
            self.set_status(StatusTone::Error, "Conductor is offline.");
        }
        cx.notify();
    }

    pub(crate) fn remove_setting_action(
        &mut self,
        setting: String,
        value: String,
        cx: &mut Context<Self>,
    ) {
        let patch = removal_patch(&self.snapshot.settings, &setting, &value);
        let field = setting.clone();
        let started = self.spawn_conductor_task(move |client, tx| async move {
            match client.patch_settings(&patch).await {
                Ok(settings) => {
                    let _ = tx.send(UiUpdate::SettingsSaved(settings));
                }
                Err(e) => {
                    let _ = tx.send(UiUpdate::Status(
                        StatusTone::Error,
                        format!("Remove failed: {e:#}"),
                    ));
                }
            }
        });
        if started {
            self.set_status(
                StatusTone::Working,
                format!("Removing {value} from {field}…"),
            );
        } else {
            self.set_status(StatusTone::Error, "Conductor is offline.");
        }
        cx.notify();
    }
}

fn removal_patch(settings: &serde_json::Value, setting: &str, value: &str) -> serde_json::Value {
    let current = setting
        .split('.')
        .try_fold(settings, |node, step| node.get(step));
    let next = match current {
        Some(serde_json::Value::Array(items)) => {
            let kept: Vec<serde_json::Value> = items
                .iter()
                .filter(|item| item.as_str() != Some(value))
                .cloned()
                .collect();
            serde_json::json!(kept)
        }
        _ => serde_json::json!(""),
    };
    serde_json::json!({ (setting): next })
}
