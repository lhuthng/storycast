//! Puts a chapter into a workspace the way `crawl.extract` will: a stand-in
//! until the crawler steps can run. The book gets the chapter, and a
//! `CrawlResult` is stored for it. From `backend/`:
//! `cargo run -p bm-kernel --example seed_chapter -- --root ../tmp/demo --book mybook --url https://site.example/1 --title "Chapter 1" chapter-1.txt`

use anyhow::{Context, Result};
use bm_kernel::{Book, ChapterId, CrawlResult, Node, NodeId, NodeKind, StepId, Unit, Workspace};
use clap::Parser;
use std::path::PathBuf;

#[derive(Parser)]
struct Args {
    /// The directory that holds `workspaces/`.
    #[arg(long, default_value = ".")]
    root: PathBuf,
    /// The workspace to put the chapter in.
    #[arg(long)]
    book: String,
    /// Where the chapter came from. Its id is made from this URL.
    #[arg(long)]
    url: String,
    #[arg(long)]
    title: String,
    /// What the crawler found the chapter written in.
    #[arg(long, default_value = "en")]
    language: String,
    /// A text file with the chapter as the crawler extracted it.
    text: PathBuf,
}

fn main() -> Result<()> {
    let args = Args::parse();
    let text = std::fs::read_to_string(&args.text)
        .with_context(|| format!("reading {}", args.text.display()))?;
    let mut ws = Workspace::open(&args.root, &args.book)?;
    let id = ChapterId::from_url(&args.url);
    let mut book: Book = ws
        .get(&Unit::Book, None)?
        .context("the workspace has no Book")?;
    if !book.chapters().contains(&id) {
        let ordinal = book.chapters().len() as u32 + 1;
        book.tree.push(Node {
            id: NodeId::Chapter { id },
            kind: NodeKind::Chapter,
            ordinal,
            title: args.title.clone(),
            url: Some(args.url.clone()),
            chapter: None,
            children: Vec::new(),
        });
        ws.put(&Unit::Book, &book)?;
    }
    let result = CrawlResult {
        chapter: id,
        url: args.url,
        title: args.title,
        text,
        language: args.language,
    };
    ws.seed(StepId::CrawlExtract, &Unit::Chapter { id }, &result)?;
    println!("{id}");
    Ok(())
}
