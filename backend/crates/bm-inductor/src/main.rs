//! Inductor: control API + scheduler. Workers report facts; this decides.
use crate::aws_cli::aws_cmd;
use crate::book::cmd_backup;
use crate::book::cmd_check;
use crate::book::cmd_crawl;
use crate::book::cmd_digest;
use crate::book::cmd_excerpts;
use crate::book::BackupOpts;
use crate::book::ExcerptOpts;
use crate::commands::cmd_provision;
use crate::commands::cmd_quote_scan;
use crate::commands::cmd_retag;
use crate::commands::cmd_roster_add_sample;
use crate::commands::cmd_roster_migrate_cast;
use crate::commands::cmd_roster_pack_install;
use crate::commands::cmd_roster_pack_list;
use crate::commands::cmd_roster_repair_gender;
use crate::preset::workspace_cmd;
use crate::provision::check_bins;
use crate::serve::cmd_serve;

mod api;
mod aws_ops;
mod backend;
mod cloud;
mod dispatch;
mod instabox_ops;
mod manual;
mod releases;
mod roster;
mod segments;
mod state;
mod tui;
mod tunnel;

use bm_core::{config::Settings, Layout};
use bm_proto::Machine;
use clap::{Parser, Subcommand};

/// Settings from disk with the resolved layout's engine when the file names none.
pub(crate) fn settings_for(layout: &Layout) -> Settings {
    let mut settings = Settings::load(&layout.settings());
    if settings.engine.trim().is_empty() {
        settings.engine = layout.engine.clone();
    }
    settings
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    // The dashboard and `workspace` are the management plane: they must open
    let manages = matches!(&cli.cmd, Cmd::Workspace { .. } | Cmd::Tui { .. });
    let (mut layout, mut pointer_problem) = match cli.root {
        Some(r) if manages => Layout::resolve_or_root(r),
        Some(r) => (Layout::resolve(r)?, None),
        None if manages => Layout::resolve_or_root(Layout::find_root()?),
        None => (Layout::discover()?, None),
    };
    // One-time history migration, before anything resolves a path through the
    if let Some(name) = layout.migrate_adapter_tree().unwrap_or(None) {
        println!(
            "adapter '{name}': prompts/ moved under adapters/{name}/ — the language has its own tree now"
        );
        // Re-read: the name the pointer now carries is what every path below
        let (relaid, problem) = Layout::resolve_or_root(layout.root.clone());
        layout = relaid;
        if problem.is_some() {
            pointer_problem = problem;
        }
    }
    let settings = settings_for(&layout);
    // One-time migration: first run after the upgrade seeds `.bm/llm.json`
    bm_core::config::LlmConfig::load_or_seed(&layout.root, &settings);
    // `roster` and `workspace` are local file work: requiring ssh/rsync/ffmpeg
    if !matches!(
        &cli.cmd,
        Cmd::Roster { .. }
            | Cmd::Digest { .. }
            | Cmd::Crawl { .. }
            | Cmd::Backup { .. }
            | Cmd::Excerpts { .. }
            | Cmd::QuoteScan { .. }
            | Cmd::Workspace { .. }
            | Cmd::Aws { .. }
            | Cmd::Ibx { .. }
            | Cmd::Asset { .. }
            | Cmd::Profile { .. }
    ) {
        check_bins()?;
    }
    match cli.cmd {
        Cmd::Serve {
            port,
            bind,
            start,
            count,
            go,
        } => cmd_serve(layout, settings, port, &bind, start, count, go).await,
        Cmd::Provision {
            r#box,
            addr,
            user,
            port,
            key,
            api_port,
            force,
            release_repo,
        } => {
            // A linked box fills every flag it stored; explicit flags win for
            let linked = r#box
                .as_deref()
                .map(|name| {
                    bm_core::provision::load_boxes(&layout.machines())
                        .into_iter()
                        .find(|b| b.name == name)
                        .ok_or_else(|| {
                            anyhow::anyhow!("no linked box {name:?} (see `link --help`)")
                        })
                })
                .transpose()?;
            let addr = addr
                .or_else(|| linked.as_ref().map(|b| b.addr.clone()))
                .ok_or_else(|| anyhow::anyhow!("provision needs --box or --addr"))?;
            // clap's defaults must not shadow a linked value: only an
            let user = if user != "thang" {
                user
            } else {
                linked.as_ref().map(|b| b.user.clone()).unwrap_or(user)
            };
            let port = if port != 22 {
                port
            } else {
                linked.as_ref().map(|b| b.port).unwrap_or(port)
            };
            let key = key
                .or_else(|| linked.as_ref().and_then(|b| b.key.clone()))
                .or_else(|| settings.ssh.key.clone());
            cmd_provision(layout, addr, user, port, key, api_port, force, release_repo).await
        }
        Cmd::Segments {
            from,
            collect,
            prune,
            dry_run,
        } => {
            // Separate paths: the report hashes every local byte (~100s on a
            settings.engine_name()?;
            if prune {
                segments::cmd_prune(&layout, &settings, !dry_run)
            } else {
                segments::cmd_segments(&layout, &settings, &from, collect, dry_run)
            }
        }
        Cmd::Retag { api, dry_run } => cmd_retag(&api, dry_run).await,
        Cmd::Digest {
            chapter,
            analyzer,
            write,
            json,
        } => {
            settings.engine_name()?;
            cmd_digest(
                &layout,
                &settings,
                chapter,
                analyzer.as_deref(),
                write,
                json,
            )
            .await
        }
        Cmd::Crawl {
            start,
            count,
            force,
        } => cmd_crawl(&layout, &settings, start, count, force).await,
        Cmd::Backup {
            start,
            through,
            analyzer,
            api,
            inductor,
            model,
            retries,
            dry_run,
        } => {
            settings.engine_name()?;
            cmd_backup(
                &layout,
                settings,
                BackupOpts {
                    start,
                    through,
                    analyzer,
                    model,
                    model_api: api,
                    inductor,
                    retries,
                    dry_run,
                },
            )
            .await
        }
        Cmd::Excerpts {
            start,
            through,
            analyzer,
            api,
            model,
            retries,
            force,
            dry_run,
        } => {
            settings.engine_name()?;
            cmd_excerpts(
                &layout,
                settings,
                ExcerptOpts {
                    start,
                    through,
                    analyzer,
                    model,
                    model_api: api,
                    retries,
                    force,
                    dry_run,
                },
            )
            .await
        }
        Cmd::QuoteScan {
            semantic,
            analyzer,
            verbose,
        } => cmd_quote_scan(&layout, &settings, analyzer.as_deref(), verbose, semantic).await,
        Cmd::Link {
            name,
            addr,
            user,
            port,
            key,
        } => {
            let bxo = bm_core::provision::LinkedBox {
                name: name.clone(),
                addr,
                user,
                port,
                key,
                role: "worker".into(),
                task_policy: None,
                accepting_work: true,
                tts_threads: None,
                expires_at: None,
                provider: None,
                provider_id: None,
                base_url: None,
            };
            bm_core::provision::save_box(&layout.machines(), &bxo)?;
            println!("linked {name} -> {}", layout.machines().display());
            Ok(())
        }
        Cmd::Tui { api, once } => {
            // A stale pointer is why this dashboard opened on the root: say so
            if let Some(problem) = &pointer_problem {
                eprintln!("warning: {problem}");
            }
            if once {
                tui::snapshot(&api).await
            } else {
                tui::run(&api, layout).await
            }
        }
        Cmd::Roster { cmd } => match cmd {
            RosterCmd::MigrateCast { dry_run } => cmd_roster_migrate_cast(&layout, dry_run),
            RosterCmd::RepairGender { dry_run } => cmd_roster_repair_gender(&layout, dry_run),
            RosterCmd::AddSample { path, tags, name } => {
                cmd_roster_add_sample(&layout, &path, tags, name)
            }
            RosterCmd::PackInstall {
                name,
                latest,
                version,
                tree,
            } => cmd_roster_pack_install(&layout, &name, latest, version, tree).await,
            RosterCmd::PackList => cmd_roster_pack_list(&layout),
        },
        Cmd::Workspace { cmd } => {
            for line in workspace_cmd(&layout.root, cmd)? {
                println!("{line}");
            }
            Ok(())
        }
        Cmd::Aws { cmd } => {
            for line in aws_cmd(&layout.root, cmd)? {
                println!("{line}");
            }
            Ok(())
        }
        Cmd::Ibx { cmd } => {
            for line in instabox_ops::cmd(&layout.root, cmd)? {
                println!("{line}");
            }
            Ok(())
        }
        Cmd::Asset { cmd } => match cmd {
            AssetCmd::Resolve { dry_run } => {
                let report = bm_core::compose::resolve(&layout.assets(), dry_run)?;
                println!("assets/ — {}", report.summary());
                if !dry_run && !report.deps.is_empty() {
                    println!(
                        "  built on {}",
                        report
                            .deps
                            .iter()
                            .map(|d| format!("{} ({})", d.name, &d.hash[..8.min(d.hash.len())]))
                            .collect::<Vec<_>>()
                            .join(", ")
                    );
                }
                Ok(())
            }
        },
        Cmd::Profile { cmd } => match cmd {
            ProfileCmd::Update {
                dry_run,
                force,
                repo,
            } => {
                // `reqwest::blocking` builds a runtime of its own, and dropping
                let layout = layout.clone();
                let settings = settings.clone();
                let task = tokio::task::spawn_blocking(move || {
                    releases::cmd_update(&layout, &settings, repo.as_deref(), dry_run, force)
                });
                match task.await {
                    Ok(result) => result,
                    Err(e) => Err(anyhow::anyhow!("the update did not finish: {e}")),
                }
            }
            ProfileCmd::Fetch {
                name,
                piece,
                version,
                repo,
            } => {
                // `reqwest::blocking` builds a runtime of its own, and dropping
                // one inside tokio's is a panic — so the fetch runs off the
                // runtime thread, the same way `update` does.
                let layout = layout.clone();
                let settings = settings.clone();
                let task = tokio::task::spawn_blocking(move || {
                    releases::cmd_fetch(
                        &layout,
                        &settings,
                        &name,
                        &piece,
                        version.as_deref(),
                        repo.as_deref(),
                    )
                });
                match task.await {
                    Ok(result) => result,
                    Err(e) => Err(anyhow::anyhow!("the fetch did not finish: {e}")),
                }
            }
            ProfileCmd::Check => {
                let (lines, ok) = profile_check(&layout, &settings)?;
                for line in &lines {
                    println!("{line}");
                }
                if ok {
                    return Ok(());
                }
                anyhow::bail!(
                    "the adapter, the binding and the engine disagree — no digest or \
                     render will be offered until one of them changes"
                );
            }
            ProfileCmd::Manifest {
                name,
                piece,
                version,
                force,
                dep: dep_manifest,
            } => {
                let Some(piece) = bm_core::profile::Piece::from_noun(&piece) else {
                    anyhow::bail!("unknown piece '{piece}' (pack|adapter)");
                };
                // The gate first, so a stale tree is refused before anything is
                let stale = bm_core::profile::stale_dependencies(&layout)?;
                if !stale.is_empty() && !force {
                    anyhow::bail!(
                        "{} moved since the last resolve — `asset resolve` to rebuild this tree, or --force to pack what is on disk",
                        stale.join(", ")
                    );
                }
                // `--dep` releases a dependency tree itself (`assets/_extends/<dep>`
                let manifest = if dep_manifest {
                    bm_core::profile::compute_dep_manifest(&layout, &name, &version)?
                } else {
                    bm_core::profile::compute_manifest(&layout, piece, &name, &version)?
                };
                println!("{}", serde_json::to_string_pretty(&manifest)?);
                if !stale.is_empty() {
                    eprintln!("warning: packed while {} had moved", stale.join(", "));
                }
                Ok(())
            }
        },
        Cmd::Check { url, timeout } => cmd_check(settings.clone(), url, timeout).await,
    }
}

/// The adapter, the binding and the engine, as printable lines, plus whether
fn profile_check(layout: &Layout, settings: &Settings) -> anyhow::Result<(Vec<String>, bool)> {
    // The binding **in force**, not the checkout's pointer: a workspace owns
    let binding = bm_core::profile::in_force(layout)?;
    let declared = bm_core::adapter::in_force(layout)?;
    let verdict = bm_core::adapter::inspect(layout, &binding.pack.name, &settings.engine);
    let home = format!("{}/{}", bm_core::paths::ADAPTERS_DIR, layout.adapter);
    let mut lines = vec![format!("profile   {}", bm_core::profile::label(&binding))];
    lines.push(match &declared {
        Some(m) => {
            let mut claims = Vec::new();
            for (what, value) in [
                ("language", &m.language),
                ("pack", &m.pack),
                ("engine", &m.engine),
            ] {
                if !value.trim().is_empty() {
                    claims.push(format!("{what} {}", value.trim()));
                }
            }
            format!(
                "adapter   {home}/{} — declares {}",
                bm_core::adapter::MANIFEST,
                if claims.is_empty() {
                    "nothing".to_string()
                } else {
                    claims.join(", ")
                }
            )
        }
        None => format!(
            "adapter   {home}/ — no {}, so the language is the id's suffix",
            bm_core::adapter::MANIFEST
        ),
    });
    let from_manifest = declared
        .as_ref()
        .map(|m| !m.language.trim().is_empty())
        .unwrap_or(false);
    lines.push(format!(
        "language  {}",
        match &verdict.language {
            Some(l) if from_manifest => format!("{l} (declared)"),
            Some(l) => format!("{l} (from the id)"),
            None => "unclaimed — a pre-split adapter, which cannot be mismatched".to_string(),
        }
    ));
    let langs = bm_core::voices::languages(&settings.engine);
    lines.push(format!(
        "engine    {}{}",
        settings.engine,
        if langs.is_empty() {
            " — declares no languages".to_string()
        } else {
            format!(" — declares {}", langs.join(", "))
        }
    ));
    if layout.engine != settings.engine {
        lines.push(format!(
            "tree      engines/{} — what the load pointer names, and not the engine a run names",
            layout.engine
        ));
    }
    if verdict.agrees() {
        lines.push("verdict   ok".to_string());
        return Ok((lines, true));
    }
    for problem in &verdict.problems {
        lines.push(format!("problem   {problem}"));
    }
    Ok((lines, false))
}

#[allow(unused_imports)]
pub(crate) use aws_cli::set_json;
#[allow(unused_imports)]
pub(crate) use aws_cli::{
    aws_cli_instances, aws_cli_opt, aws_cli_raw, aws_cli_text, aws_cli_with, read_pool_doc,
    seed_pool,
};
#[allow(unused_imports)]
pub(crate) use cli::{AssetCmd, AwsCmd, Cli, Cmd, ProfileCmd, RosterCmd, WorkspaceCmd};
#[allow(unused_imports)]
pub(crate) use provision::provision_machine;
#[allow(unused_imports)]
pub(crate) use provision::{carry_task_policy, stopped, ProvisionOutcome};
#[allow(unused_imports)]
pub(crate) use stage::stage_onnx_runtime;
#[allow(unused_imports)]
pub(crate) use stage::{
    agent_binary_for, agent_binary_on_disk, agent_binary_staged, agent_candidates,
    buildable_agent_candidates, buildable_tts_candidates, cross_target_of, staged_is_fresh,
    staged_is_fresh_against, tts_binary_staged, tts_is_stale, tts_runtime_dir,
    workspace_dir_above_target,
};

mod aws_cli;
mod book;
mod cli;
mod commands;
mod preset;
mod provision;
mod serve;
mod stage;

#[cfg(test)]
mod tests;
