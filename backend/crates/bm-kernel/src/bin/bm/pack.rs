//! `bm pack`: list, stage, and install R2 registry packs.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use bm_kernel::{stage_store, InstallReport, PackKind, PackStatus, Registry};
use clap::Subcommand;

#[derive(Subcommand)]
pub(crate) enum PackCmd {
    /// List local packs, or merged R2 packs with `--remote`, with their status.
    List {
        /// Merge against the remote R2 index instead of listing local packs only.
        #[arg(long)]
        remote: bool,
        /// The registry base URL; defaults to the resolved config.
        #[arg(long)]
        registry: Option<String>,
        /// Only list packs of this kind.
        #[arg(long)]
        kind: Option<String>,
    },
    /// Stage local packs into a directory ready for R2 upload.
    Stage {
        /// The directory to write `blobs/`, manifests, and `index.json` into.
        out_dir: PathBuf,
        /// Only stage packs of this kind.
        #[arg(long)]
        kind: Option<String>,
    },
    /// Install remote packs into the local store.
    Install {
        /// Pack specs as `<kind>/<id>`.
        specs: Vec<String>,
        /// Install every remote pack in the registry index.
        #[arg(long)]
        all: bool,
        /// Restrict to one pack kind (with `--all`, or as the kind for bare id specs).
        #[arg(long)]
        kind: Option<String>,
        /// The registry base URL; defaults to the resolved config.
        #[arg(long)]
        registry: Option<String>,
    },
}

pub(crate) fn run(command: PackCmd, store_dir: &Path, registry_url: String) -> Result<()> {
    match command {
        PackCmd::List {
            remote,
            registry,
            kind,
        } => {
            let kind = parse_kind(kind.as_deref())?;
            let registry = Registry::new(store_dir, registry.unwrap_or(registry_url));
            if remote {
                for pack in registry.merged()? {
                    if kind.is_some_and(|wanted| pack.entry.kind != wanted) {
                        continue;
                    }
                    let entry = &pack.entry;
                    println!(
                        "{}",
                        pack_line(
                            pack.status,
                            entry.kind,
                            &entry.id,
                            &entry.version,
                            entry.item_count,
                            entry.total_bytes
                        )
                    );
                }
            } else {
                for entry in registry.scan_local()? {
                    if kind.is_some_and(|wanted| entry.kind != wanted) {
                        continue;
                    }
                    println!(
                        "{}",
                        pack_line(
                            PackStatus::LocalOnly,
                            entry.kind,
                            &entry.id,
                            &entry.version,
                            entry.item_count,
                            entry.total_bytes
                        )
                    );
                }
            }
            Ok(())
        }
        PackCmd::Stage { out_dir, kind } => {
            let kinds: Vec<PackKind> = parse_kind(kind.as_deref())?.into_iter().collect();
            let report = stage_store(store_dir, &out_dir, &kinds)?;
            println!(
                "staged {} packs ({} blobs written, {} reused, {} bytes) into {}",
                report.packs,
                report.blobs_written,
                report.blobs_reused,
                report.total_bytes,
                out_dir.display()
            );
            Ok(())
        }
        PackCmd::Install {
            specs,
            all,
            kind,
            registry,
        } => {
            let kind_filter = parse_kind(kind.as_deref())?;
            let registry = Registry::new(store_dir, registry.unwrap_or(registry_url));
            let mut targets: Vec<(PackKind, String)> = Vec::new();
            if all {
                for entry in registry.fetch_index()?.packs {
                    if kind_filter.is_some_and(|wanted| entry.kind != wanted) {
                        continue;
                    }
                    targets.push((entry.kind, entry.id));
                }
            }
            for spec in specs {
                targets.push(parse_spec(&spec, kind_filter)?);
            }
            for (kind, id) in targets {
                let report = registry.install_pack(kind, &id)?;
                println!("{}", install_line(&report));
            }
            Ok(())
        }
    }
}

fn pack_line(
    status: PackStatus,
    kind: PackKind,
    id: &str,
    version: &str,
    item_count: u64,
    total_bytes: u64,
) -> String {
    let status = match status {
        PackStatus::Installed => "installed",
        PackStatus::UpdateAvailable => "update-available",
        PackStatus::RemoteOnly => "remote-only",
        PackStatus::LocalOnly => "local-only",
        PackStatus::LocalModified => "local-modified",
    };
    format!(
        "{status:<16} {}/{id} {version} items={item_count} bytes={total_bytes}",
        kind.as_str()
    )
}

fn install_line(report: &InstallReport) -> String {
    format!(
        "installed {}/{} {} -> {} ({} downloaded, {} reused, {} bytes)",
        report.kind.as_str(),
        report.id,
        report.version,
        report.dest.display(),
        report.downloaded,
        report.reused,
        report.total_bytes
    )
}

fn parse_kind(text: Option<&str>) -> Result<Option<PackKind>> {
    match text {
        None => Ok(None),
        Some(text) => PackKind::parse(text)
            .map(Some)
            .with_context(|| format!("unknown pack kind: {text}")),
    }
}

fn parse_spec(spec: &str, kind_filter: Option<PackKind>) -> Result<(PackKind, String)> {
    match spec.split_once('/') {
        Some((kind_text, id)) => {
            let kind = PackKind::parse(kind_text)
                .with_context(|| format!("unknown pack kind: {kind_text}"))?;
            if kind_filter.is_some_and(|wanted| wanted != kind) {
                bail!("pack spec {spec:?} is not kind {}", kind.as_str());
            }
            if id.is_empty() {
                bail!("pack spec {spec:?} names no id");
            }
            Ok((kind, id.to_owned()))
        }
        None => match kind_filter {
            Some(kind) => Ok((kind, spec.to_owned())),
            None => bail!("pack spec {spec:?} must be <kind>/<id>"),
        },
    }
}
