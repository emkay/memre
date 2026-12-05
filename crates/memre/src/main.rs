mod server;
mod watch;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use memre_core::note::NoteKind;
use memre_core::{Config, Vault};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, RwLock};

/// Remember what you've been doing: markdown notes, tags and links.
#[derive(Parser)]
#[command(version, about)]
struct Cli {
    /// Notes directory (overrides config file and MEMRE_DIR).
    #[arg(long, global = true)]
    dir: Option<PathBuf>,
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Create a note (or with --recipe, a Cooklang recipe) and open it in $EDITOR.
    New {
        /// Title; the filename is its slug.
        title: Vec<String>,
        /// Tag to add (repeatable).
        #[arg(short, long = "tag")]
        tags: Vec<String>,
        /// Create a `.cook` recipe instead of a markdown note.
        #[arg(short, long)]
        recipe: bool,
        /// Create the file but don't open the editor.
        #[arg(long)]
        no_edit: bool,
    },
    /// Open a note in $EDITOR, by slug, alias, id or best search match.
    Edit { query: Vec<String> },
    /// List notes, newest first.
    Ls {
        #[arg(short, long = "tag")]
        tags: Vec<String>,
    },
    /// Full-text search.
    Search {
        query: Vec<String>,
        #[arg(short, long = "tag")]
        tags: Vec<String>,
    },
    /// Show the notes most similar to a note, with how each score was made.
    Similar { note: Vec<String> },
    /// List tags with how many notes use each.
    Tags,
    /// Retitle a note: renames the file, keeps the old slug as an alias and
    /// rewrites [[links]] in other notes.
    Mv { note: String, new_title: Vec<String> },
    /// Give every note a stable id and report problems.
    Index,
    /// Run the web UI.
    Serve {
        #[arg(short, long)]
        port: Option<u16>,
    },
    /// Print the HTTP API's OpenAPI document.
    Openapi,
}

fn main() -> Result<()> {
    // Exit quietly when piped into `head` and friends instead of panicking.
    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    let cli = Cli::parse();
    let mut config = Config::load()?;
    if let Some(dir) = cli.dir {
        config.notes_dir = memre_core::config::expand_tilde(&dir);
    }
    let dir = config.notes_dir.clone();

    match cli.command {
        Cmd::New { title, tags, recipe, no_edit } => {
            let title = if title.is_empty() {
                chrono::Local::now().format("%Y-%m-%d %H%M").to_string()
            } else {
                title.join(" ")
            };
            let mut vault = open_assigning_ids(&config)?;
            let kind = if recipe { NoteKind::Recipe } else { NoteKind::Markdown };
            let path = vault.create(&title, &tags, kind)?.path.clone();
            println!("{}", path.display());
            if !no_edit {
                edit(&mut vault, &path)?;
            }
        }
        Cmd::Edit { query } => {
            let query = query.join(" ");
            let mut vault = open_assigning_ids(&config)?;
            let id = find(&vault, &query)?;
            let path = vault.get(&id).context("note vanished")?.path.clone();
            edit(&mut vault, &path)?;
        }
        Cmd::Ls { tags } => {
            let vault = open(&config)?;
            for n in vault.list(&tags) {
                print_summary(&n);
            }
        }
        Cmd::Search { query, tags } => {
            let vault = open(&config)?;
            for hit in vault.search(&query.join(" "), &tags, 20)? {
                print_summary(&hit.note);
            }
        }
        Cmd::Similar { note } => {
            let note = note.join(" ");
            let vault = open(&config)?;
            let id = find(&vault, &note)?;
            println!("{:>5}  {:>4}  {:>4}  {:<4}  note", "score", "text", "tags", "link");
            for s in vault.similar(&id) {
                println!(
                    "{:>5.2}  {:>4.2}  {:>4.2}  {:<4}  {}{}",
                    s.score,
                    s.text,
                    s.tags,
                    if s.linked { "yes" } else { "" },
                    s.note.title,
                    if s.shared_tags.is_empty() { String::new() } else { format!("  (#{})", s.shared_tags.join(" #")) },
                );
            }
        }
        Cmd::Tags => {
            for t in open(&config)?.tags() {
                println!("{:>5}  {}", t.count, t.tag);
            }
        }
        Cmd::Mv { note, new_title } => {
            if new_title.is_empty() {
                bail!("give a new title");
            }
            let mut vault = open_assigning_ids(&config)?;
            let id = vault.resolve(&note).with_context(|| format!("no note {note:?}"))?.id.clone();
            let r = vault.rename(&id, &new_title.join(" "))?;
            println!("{} -> {}", r.old_slug, r.new_path.display());
            for slug in r.rewritten {
                println!("  updated links in {slug}");
            }
            for (slug, reason) in &r.failed {
                eprintln!("  couldn't update links in {slug}: {reason}");
            }
        }
        Cmd::Index => {
            let vault = open_assigning_ids(&config)?;
            println!("{} notes in {}", vault.len(), vault.root().display());
        }
        Cmd::Serve { port } => {
            let vault = Arc::new(RwLock::new(open_assigning_ids(&config)?));
            println!("memre: {} notes in {}", vault.read().unwrap().len(), dir.display());
            let (changes, _) = tokio::sync::broadcast::channel(64);
            watch::spawn(vault.clone(), changes.clone())?;
            tokio::runtime::Runtime::new()?
                .block_on(server::serve(server::App::new(vault, changes), port.unwrap_or(config.port)))?;
        }
        Cmd::Openapi => println!("{}", server::openapi_json()?),
    }
    Ok(())
}

/// The notes folder, read-only, with the configured graph settings.
fn open(config: &Config) -> Result<Vault> {
    Ok(Vault::open(&config.notes_dir)?.with_similarity(config.similarity))
}

/// The notes folder, giving id-less notes an id, with the configured graph settings.
fn open_assigning_ids(config: &Config) -> Result<Vault> {
    Ok(Vault::open_assigning_ids(&config.notes_dir)?.with_similarity(config.similarity))
}

fn print_summary(n: &memre_core::NoteSummary) {
    let tags = n.tags.iter().map(|t| format!("#{t}")).collect::<Vec<_>>().join(" ");
    println!("{:<32} {:<40} {}", n.slug, n.title, tags);
}

/// A note's id by slug, alias, id or title, falling back to the best search hit.
fn find(vault: &Vault, query: &str) -> Result<String> {
    if let Some(n) = vault.resolve(query) {
        return Ok(n.id.clone());
    }
    let hits = vault.search(query, &[], 1)?;
    let hit = hits.first().with_context(|| format!("no note matches {query:?}"))?;
    Ok(hit.note.id.clone())
}

/// Run `$VISUAL`/`$EDITOR` on `path`, then make sure the note has an id.
fn edit(vault: &mut Vault, path: &Path) -> Result<()> {
    let editor = std::env::var("VISUAL")
        .or_else(|_| std::env::var("EDITOR"))
        .unwrap_or_else(|_| "vi".into());
    // Allow things like `EDITOR="code --wait"`.
    let mut parts = editor.split_whitespace();
    let program = parts.next().context("empty $EDITOR")?;
    let status = Command::new(program)
        .args(parts)
        .arg(path)
        .status()
        .with_context(|| format!("running {editor}"))?;
    if !status.success() {
        bail!("{editor} exited with {status}");
    }
    if path.exists() {
        vault.ensure_id(path)?;
    }
    Ok(())
}
