//! `bm import`: ingest local EPUB, TXT, Markdown, or chapter/volume folders into a workspace.

use std::path::{Path, PathBuf};

use anyhow::Result;
use bm_kernel::{import_into_workspace, read_local, Granularity, ImportOptions, Node, NodeKind, Workspace};
use clap::{Args, ValueEnum};

#[derive(Debug, Clone, Copy, ValueEnum)]
pub(crate) enum CliGranularity {
    Auto,
    File,
    Headings,
}

impl From<CliGranularity> for Granularity {
    fn from(g: CliGranularity) -> Self {
        match g {
            CliGranularity::Auto => Granularity::Auto,
            CliGranularity::File => Granularity::File,
            CliGranularity::Headings => Granularity::Headings,
        }
    }
}

#[derive(Args, Debug)]
pub(crate) struct ImportArgs {
    /// Workspace name (under `<root>/workspaces/<name>`).
    pub(crate) name: String,
    /// Path to an `.epub`, `.txt`, `.md` file, or a folder of chapters/volumes.
    pub(crate) path: PathBuf,
    /// How files map into chapters: `auto`, `file` (1 file/EPUB = 1 chapter), or `headings`.
    #[arg(long, value_enum, default_value_t = CliGranularity::Auto)]
    pub(crate) granularity: CliGranularity,
    /// Append this import under a named Volume node.
    #[arg(long)]
    pub(crate) volume: Option<String>,
    /// Override detected book language (e.g. `en-US`, `vi-VN`).
    #[arg(long)]
    pub(crate) lang: Option<String>,
    /// Override book title.
    #[arg(long)]
    pub(crate) title: Option<String>,
    /// Heading prefix used to split a single plain-text file into chapters.
    #[arg(long)]
    pub(crate) split_marker: Option<String>,
    /// Keep cover/copyright/short frontmatter items instead of filtering them.
    #[arg(long)]
    pub(crate) include_all: bool,
    /// Inspect detected chapters and warnings without writing to the workspace.
    #[arg(long)]
    pub(crate) dry_run: bool,
}

pub(crate) fn run_import(root: &Path, args: ImportArgs) -> Result<()> {
    let options = ImportOptions {
        granularity: args.granularity.into(),
        include_all: args.include_all,
        volume: args.volume,
        language: args.lang,
        title: args.title,
        split_marker: args.split_marker,
    };

    if args.dry_run {
        let default_lang = Workspace::open(root, &args.name)
            .ok()
            .and_then(|ws| {
                ws.settings()
                    .get("language.target")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| "en-US".to_owned());
        let imported = read_local(&args.path, &options, &default_lang)?;
        println!("Title:    {}", imported.book.title);
        println!("Source:   {}", imported.book.source);
        println!("Chapters: {}", imported.chapters.len());
        let words_by_id: std::collections::BTreeMap<_, _> = imported
            .chapters
            .iter()
            .map(|c| (c.id, c.words))
            .collect();
        print_tree(&imported.book.tree, &words_by_id, 0);
        if !imported.skipped.is_empty() {
            println!("Skipped ({}): {}", imported.skipped.len(), imported.skipped.join(", "));
        }
        for w in &imported.warnings {
            println!("Warning:  {w}");
        }
        return Ok(());
    }

    let mut ws = Workspace::open(root, &args.name)?;
    let summary = import_into_workspace(&mut ws, &args.path, &options)?;
    println!(
        "Imported '{}' ({} chapters, {} new/updated)",
        summary.title, summary.chapters_total, summary.chapters_written
    );
    if !summary.skipped.is_empty() {
        println!("Skipped ({}): {}", summary.skipped.len(), summary.skipped.join(", "));
    }
    for w in &summary.warnings {
        println!("Warning: {w}");
    }
    Ok(())
}

fn print_tree(
    nodes: &[Node],
    words: &std::collections::BTreeMap<bm_kernel::ChapterId, usize>,
    depth: usize,
) {
    let indent = "  ".repeat(depth);
    for node in nodes {
        match node.kind {
            NodeKind::Volume | NodeKind::Section => {
                println!("{indent}[{}] {}", kind_label(node.kind), node.title);
                print_tree(&node.children, words, depth + 1);
            }
            NodeKind::Chapter => {
                let wc = match node.id {
                    bm_kernel::NodeId::Chapter { id } => words.get(&id).copied().unwrap_or(0),
                    _ => 0,
                };
                println!("{indent}{:>3}. {} ({wc} words)", node.ordinal, node.title);
            }
        }
    }
}

fn kind_label(kind: NodeKind) -> &'static str {
    match kind {
        NodeKind::Volume => "Volume",
        NodeKind::Section => "Section",
        NodeKind::Chapter => "Chapter",
    }
}
