//! The notes directory and everything derived from it.

use crate::fsutil;
use crate::note::{Frontmatter, MARKDOWN_OPTIONS, Note, NoteKind, split_frontmatter};
use crate::search::SearchIndex;
use crate::similarity::{self, Edge, Graph, Params};
use pulldown_cmark::{Event, LinkType, Parser, Tag};
use crate::slug::{normalize_tag, slugify, split_tag_list};
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use regex::Regex;
use schemars::JsonSchema;
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct NoteSummary {
    pub id: String,
    pub kind: NoteKind,
    /// When the note was written (frontmatter `created`), if known.
    pub created: Option<DateTime<Utc>>,
    pub slug: String,
    pub title: String,
    pub tags: Vec<String>,
    pub modified: DateTime<Utc>,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct SearchHit {
    pub note: NoteSummary,
    pub score: f32,
    pub snippet: String,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct TagCount {
    pub tag: String,
    pub count: usize,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct LinkRef {
    pub slug: String,
    /// `None` when the link points at a note that doesn't exist.
    pub note: Option<NoteSummary>,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct Similar {
    pub note: NoteSummary,
    pub score: f32,
    pub text: f32,
    pub tags: f32,
    pub linked: bool,
    pub shared_tags: Vec<String>,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct GraphNode {
    #[serde(flatten)]
    pub note: NoteSummary,
    /// Number of edges in the full graph.
    pub degree: usize,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct GraphView {
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<Edge>,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct NoteDetail {
    pub note: NoteSummary,
    pub aliases: Vec<String>,
    pub html: String,
    pub markdown: String,
    pub links: Vec<LinkRef>,
    pub backlinks: Vec<NoteSummary>,
    /// Neighbours in the similarity graph, strongest first.
    pub similar: Vec<Similar>,
    /// Present for recipes.
    pub recipe: Option<RecipeInfo>,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct RecipeInfo {
    /// The recipe's own `servings`, if numeric (scaling needs it).
    pub base_servings: Option<u32>,
    /// What `html` was scaled to, if it was.
    pub servings: Option<u32>,
    /// Why the recipe didn't parse; `html` then shows the error.
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct RenameReport {
    pub old_slug: String,
    pub new_slug: String,
    pub new_path: PathBuf,
    /// Slugs of notes whose `[[links]]` were rewritten.
    pub rewritten: Vec<String>,
    /// Notes whose links couldn't be rewritten (slug, reason). The rename
    /// itself still happened.
    pub failed: Vec<(String, String)>,
}

pub struct Vault {
    root: PathBuf,
    notes: HashMap<String, Note>,
    path_ids: HashMap<PathBuf, String>,
    /// Link key → id. A note's own filename beats another note's alias:
    /// exact filename, then slugified filename, then aliases.
    slugs: HashMap<String, String>,
    search: SearchIndex,
    params: Params,
    /// Rebuilt on first use after any change.
    graph: Mutex<Option<Arc<Graph>>>,
}

static WIKILINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[\[([^\]|#]+)(#[^\]|]*)?(\|[^\]]*)?\]\]").unwrap());

impl Vault {
    /// Load every note in `root` without changing any file. Notes without an
    /// `id` get a temporary `~slug` one; duplicates are skipped.
    pub fn open(root: &Path) -> Result<Vault> {
        Vault::load(root, false)
    }

    /// Load every note in `root`, writing a fresh `id` into any note that
    /// lacks one or shares another note's (e.g. a copied file).
    pub fn open_assigning_ids(root: &Path) -> Result<Vault> {
        Vault::load(root, true)
    }

    fn load(root: &Path, assign_ids: bool) -> Result<Vault> {
        std::fs::create_dir_all(root).with_context(|| format!("creating {}", root.display()))?;
        let root = root.canonicalize()?;
        let mut vault = Vault {
            root,
            notes: HashMap::new(),
            path_ids: HashMap::new(),
            slugs: HashMap::new(),
            search: SearchIndex::new()?,
            params: Params::default(),
            graph: Mutex::new(None),
        };
        let mut paths: Vec<PathBuf> = std::fs::read_dir(&vault.root)?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| vault.is_note_path(p))
            .filter(|p| {
                // Symlinks could point anywhere (~/.ssh/id_rsa, /dev/zero), and
                // giving one an id would copy its target into the folder.
                let regular = fsutil::is_regular_file(p);
                if !regular {
                    eprintln!("memre: skipping {}: not a regular file", p.display());
                }
                regular
            })
            .collect();
        paths.sort();
        for path in paths {
            let mut note = match Note::load(&path) {
                Ok(n) => n,
                Err(e) => {
                    eprintln!("memre: skipping {}: {e:#}", path.display());
                    continue;
                }
            };
            let duplicate = vault.notes.contains_key(&note.id);
            if assign_ids && (!note.has_stable_id() || duplicate) {
                match with_new_id(&note) {
                    Ok(saved) => note = saved,
                    // Keep going: one unwritable file shouldn't stop the rest
                    // loading. The note keeps its temporary `~slug` id.
                    Err(e) => eprintln!("memre: couldn't give {} an id: {e:#}", path.display()),
                }
            }
            if vault.notes.contains_key(&note.id) {
                eprintln!("memre: {} reuses id {}; skipping", path.display(), note.id);
                continue;
            }
            vault.insert(note)?;
        }
        vault.search.commit()?;
        vault.rebuild_slugs();
        Ok(vault)
    }

    /// Use these graph settings instead of the defaults.
    pub fn with_similarity(mut self, params: Params) -> Self {
        self.params = params;
        *self.graph.get_mut().unwrap() = None;
        self
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn len(&self) -> usize {
        self.notes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.notes.is_empty()
    }

    /// Top-level, visible `*.md` and `*.cook` files only.
    pub fn is_note_path(&self, path: &Path) -> bool {
        path.parent() == Some(self.root.as_path())
            && NoteKind::from_path(path).is_some()
            && !path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with('.'))
    }

    fn insert(&mut self, note: Note) -> Result<()> {
        self.search.upsert(&note)?;
        self.path_ids.insert(note.path.clone(), note.id.clone());
        self.notes.insert(note.id.clone(), note);
        Ok(())
    }

    /// Rebuild the link-key map (see [`slugs`](Self::slugs) for precedence).
    /// Each pass overwrites the one before, so later passes win.
    fn rebuild_slugs(&mut self) {
        *self.graph.get_mut().unwrap() = None;
        self.slugs.clear();
        for note in self.notes.values() {
            for alias in &note.frontmatter.aliases {
                self.slugs.entry(slugify(alias)).or_insert_with(|| note.id.clone());
            }
        }
        for note in self.notes.values() {
            // Recipe files are often named like titles (`Chili Con Carne.cook`),
            // and links are always slugified.
            self.slugs.insert(slugify(&note.slug), note.id.clone());
        }
        for note in self.notes.values() {
            self.slugs.insert(note.slug.clone(), note.id.clone());
        }
    }

    /// Re-read one file after it changed on disk. Returns the note's id.
    pub fn reload_path(&mut self, path: &Path) -> Result<Option<String>> {
        let id = self.load_path(path)?;
        self.finish()?;
        Ok(id)
    }

    /// Re-read a batch of changed (or deleted) files with a single index
    /// commit. Files that can't be loaded are returned with the reason; the
    /// rest of the batch still applies.
    pub fn reload_paths<'a>(
        &mut self,
        paths: impl IntoIterator<Item = &'a Path>,
    ) -> Result<Vec<(PathBuf, anyhow::Error)>> {
        let mut failed = Vec::new();
        for path in paths {
            if let Err(e) = self.load_path(path) {
                failed.push((path.to_path_buf(), e));
            }
        }
        self.finish()?;
        Ok(failed)
    }

    /// Read one file into the vault. The search index and slug map aren't
    /// updated until [`finish`](Self::finish), so batches stay cheap.
    fn load_path(&mut self, path: &Path) -> Result<Option<String>> {
        if !fsutil::path_taken(path) {
            self.forget_path(path);
            return Ok(None);
        }
        if !fsutil::is_regular_file(path) {
            self.forget_path(path);
            bail!("skipping {}: not a regular file", path.display());
        }
        let mut note = Note::load(path)?;
        if let Some(existing) = self.notes.get(&note.id)
            && existing.path != note.path
        {
            if existing.path.exists() {
                // A copy of another note (`cp a.md b.md`): give it its own id.
                note = with_new_id(&note)?;
            } else {
                // Same id at a new path: the file was renamed outside memre.
                let old = existing.path.clone();
                self.path_ids.remove(&old);
            }
        }
        // The id at this path may have changed (e.g. one was just assigned).
        if let Some(old) = self.path_ids.get(path).cloned()
            && old != note.id
        {
            self.notes.remove(&old);
            self.search.remove(&old);
        }
        let id = note.id.clone();
        self.insert(note)?;
        Ok(Some(id))
    }

    fn forget_path(&mut self, path: &Path) {
        if let Some(id) = self.path_ids.remove(path)
            // Only drop the note if it hasn't since moved elsewhere.
            && self.notes.get(&id).is_some_and(|n| n.path == path)
        {
            self.notes.remove(&id);
            self.search.remove(&id);
        }
    }

    fn finish(&mut self) -> Result<()> {
        self.search.commit()?;
        self.rebuild_slugs();
        Ok(())
    }

    pub fn get(&self, id: &str) -> Option<&Note> {
        self.notes.get(id)
    }

    /// Find a note by id, slug or alias (or anything that slugifies to one,
    /// like `Chili Con Carne`), or by its filename or path (`chili.md`,
    /// `~/notes/Chili Con Carne.cook`), as shell completion gives. Titles
    /// that don't match the filename are found by search, not here.
    pub fn resolve(&self, key: &str) -> Option<&Note> {
        let by_key = |k: &str| {
            self.notes
                .get(k)
                .or_else(|| self.slugs.get(k).and_then(|id| self.notes.get(id)))
                .or_else(|| self.slugs.get(&slugify(k)).and_then(|id| self.notes.get(id)))
        };
        by_key(key).or_else(|| {
            let path = Path::new(key);
            NoteKind::from_path(path)?;
            by_key(path.file_stem()?.to_str()?)
        })
    }

    fn summary(&self, note: &Note) -> NoteSummary {
        NoteSummary {
            id: note.id.clone(),
            kind: note.kind,
            created: note.created,
            slug: note.slug.clone(),
            title: note.title.clone(),
            tags: note.tags.clone(),
            modified: note.modified,
            path: note.path.display().to_string(),
        }
    }

    fn has_tags(note: &Note, tags: &[String]) -> bool {
        tags.iter().all(|t| note.tags.contains(t))
    }

    /// All notes carrying every tag in `tags`, newest first.
    pub fn list(&self, tags: &[String]) -> Vec<NoteSummary> {
        let tags: Vec<String> = tags.iter().map(|t| normalize_tag(t)).collect();
        let mut notes: Vec<&Note> = self.notes.values().filter(|n| Self::has_tags(n, &tags)).collect();
        notes.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| a.slug.cmp(&b.slug)));
        notes.into_iter().map(|n| self.summary(n)).collect()
    }

    pub fn search(&self, query: &str, tags: &[String], limit: usize) -> Result<Vec<SearchHit>> {
        let tags: Vec<String> = tags.iter().map(|t| normalize_tag(t)).collect();
        Ok(self
            .search
            .search(query, &tags, limit)?
            .into_iter()
            .filter_map(|h| {
                let note = self.notes.get(&h.id)?;
                Some(SearchHit { note: self.summary(note), score: h.score, snippet: h.snippet })
            })
            .collect())
    }

    /// Tag counts, most used first.
    pub fn tags(&self) -> Vec<TagCount> {
        let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
        for note in self.notes.values() {
            for tag in &note.tags {
                *counts.entry(tag).or_default() += 1;
            }
        }
        let mut out: Vec<TagCount> =
            counts.into_iter().map(|(tag, count)| TagCount { tag: tag.to_string(), count }).collect();
        out.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.tag.cmp(&b.tag)));
        out
    }

    pub fn backlinks(&self, id: &str) -> Vec<NoteSummary> {
        let mut out: Vec<&Note> = self
            .notes
            .values()
            .filter(|n| n.id != id && n.links.iter().any(|l| self.slugs.get(l).is_some_and(|t| t == id)))
            .collect();
        out.sort_by(|a, b| a.title.cmp(&b.title));
        out.into_iter().map(|n| self.summary(n)).collect()
    }

    /// Everything the UI shows for one note. Recipes are scaled to
    /// `servings` when given and the recipe declares numeric servings.
    pub fn detail(&self, id: &str, servings: Option<u32>) -> Option<NoteDetail> {
        let note = self.notes.get(id)?;
        let resolve = |slug: &str| self.slugs.get(slug).cloned();
        let recipe = (note.kind == NoteKind::Recipe).then(|| {
            let base_servings = note.recipe.as_ref().and_then(crate::recipe::base_servings);
            RecipeInfo {
                base_servings,
                servings: base_servings.and(servings),
                error: note.recipe_error.clone(),
            }
        });
        let servings = recipe.as_ref().and_then(|r| r.servings);
        Some(NoteDetail {
            recipe,
            note: self.summary(note),
            aliases: note.frontmatter.aliases.clone(),
            html: note.render(&resolve, servings),
            markdown: note.body.clone(),
            links: note
                .links
                .iter()
                .map(|slug| LinkRef {
                    slug: slug.clone(),
                    note: self.slugs.get(slug).and_then(|id| self.notes.get(id)).map(|n| self.summary(n)),
                })
                .collect(),
            backlinks: self.backlinks(id),
            similar: self.similar(id),
        })
    }

    /// The similarity graph over every note.
    pub fn graph(&self) -> Arc<Graph> {
        let mut cached = self.graph.lock().unwrap();
        cached
            .get_or_insert_with(|| {
                let mut notes: Vec<&Note> = self.notes.values().collect();
                notes.sort_by(|a, b| a.id.cmp(&b.id));
                Arc::new(similarity::build(&notes, |slug| self.slugs.get(slug).cloned(), self.params))
            })
            .clone()
    }

    pub fn similar(&self, id: &str) -> Vec<Similar> {
        let graph = self.graph();
        graph
            .neighbors(id)
            .filter_map(|e| {
                let other = if e.source == id { &e.target } else { &e.source };
                Some(Similar {
                    note: self.summary(self.notes.get(other)?),
                    score: e.score,
                    text: e.text,
                    tags: e.tags,
                    linked: e.linked,
                    shared_tags: e.shared_tags.clone(),
                })
            })
            .collect()
    }

    /// The graph restricted to notes carrying every tag in `tags`.
    pub fn graph_view(&self, tags: &[String]) -> GraphView {
        let graph = self.graph();
        let tags: Vec<String> = tags.iter().map(|t| normalize_tag(t)).collect();
        let mut nodes: Vec<GraphNode> = self
            .notes
            .values()
            .filter(|n| Self::has_tags(n, &tags))
            .map(|n| GraphNode { note: self.summary(n), degree: graph.degree(&n.id) })
            .collect();
        nodes.sort_by(|a, b| a.note.id.cmp(&b.note.id));
        let ids: std::collections::HashSet<&str> = nodes.iter().map(|n| n.note.id.as_str()).collect();
        let edges = graph
            .edges
            .iter()
            .filter(|e| ids.contains(e.source.as_str()) && ids.contains(e.target.as_str()))
            .cloned()
            .collect();
        GraphView { nodes, edges }
    }

    /// A slug no file uses and no other note answers to as an alias (taking
    /// an alias would steal that note's `[[links]]`). `owner` may keep its own.
    /// Checks both note extensions, so `chili.md` and `chili.cook` never
    /// share a slug.
    fn unused_path(&self, base_slug: &str, owner: Option<&str>, kind: NoteKind) -> (String, PathBuf) {
        let taken = |slug: &str| {
            // path_taken, not exists(): a dangling symlink must count as taken.
            [NoteKind::Markdown, NoteKind::Recipe]
                .iter()
                .any(|k| fsutil::path_taken(&self.root.join(format!("{slug}.{}", k.extension()))))
                || self.slugs.get(slug).is_some_and(|id| Some(id.as_str()) != owner)
        };
        let mut slug = base_slug.to_string();
        let mut n = 2;
        while taken(&slug) {
            slug = format!("{base_slug}-{n}");
            n += 1;
        }
        let path = self.root.join(format!("{slug}.{}", kind.extension()));
        (slug, path)
    }

    /// Create `<slug>.md` with frontmatter and an `# Title` heading, or a
    /// `<slug>.cook` recipe with a short Cooklang template.
    pub fn create(&mut self, title: &str, tags: &[String], kind: NoteKind) -> Result<&Note> {
        let (_, path) = self.unused_path(&slugify(title), None, kind);
        let mut frontmatter = Frontmatter {
            id: Some(new_id()),
            tags: split_tag_list(tags.iter().map(String::as_str)).iter().map(|t| normalize_tag(t)).collect(),
            created: Some(Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)),
            ..Default::default()
        };
        let body = match kind {
            NoteKind::Markdown => format!("\n# {title}\n\n"),
            NoteKind::Recipe => {
                // Recipes have no heading to take the title from.
                frontmatter.title = Some(title.to_string());
                frontmatter.extra.insert("servings".into(), 2.into());
                "\n-- One paragraph per step. Ingredients: @salt{1%tsp}, cookware: #pot{},\n\
                 -- timers: ~{10%minutes}. Lines starting with -- are comments.\n\n"
                    .to_string()
            }
        };
        let yaml = serde_yaml_ng::to_string(&frontmatter)?;
        fsutil::write_new(&path, format!("---\n{yaml}---\n{body}").as_bytes())?;
        let id = self.reload_path(&path)?.expect("just written");
        Ok(&self.notes[&id])
    }

    /// Give the note at `path` a stable id if it lacks one.
    pub fn ensure_id(&mut self, path: &Path) -> Result<Option<String>> {
        let note = Note::load(path)?;
        if !note.has_stable_id() {
            with_new_id(&note)?;
        }
        self.reload_path(path)
    }

    /// Rename a note to the slug of `new_title`, set its title, remember the
    /// old slug as an alias and rewrite `[[old-slug]]` links in other notes.
    ///
    /// Steps: plan the new name, write the renamed note, update the vault for
    /// it, then rewrite links elsewhere. Once the note is renamed the vault is
    /// always brought up to date; links that couldn't be rewritten are listed
    /// in [`RenameReport::failed`] rather than aborting halfway.
    pub fn rename(&mut self, id: &str, new_title: &str) -> Result<RenameReport> {
        let Some(note) = self.notes.get(id) else { bail!("no note with id {id}") };
        if !note.has_stable_id() {
            bail!("{} has no id yet; run `memre index` first", note.path.display());
        }
        let mut note = Note::load(&note.path)?;
        let old_slug = note.slug.clone();
        let old_path = note.path.clone();
        // Links compare slugified names (a recipe file may be `Chili Con Carne.cook`).
        let old_key = slugify(&old_slug);
        let target = slugify(new_title);
        let (new_slug, new_path) = if target == old_key {
            (old_slug.clone(), old_path.clone())
        } else {
            self.unused_path(&target, Some(id), note.kind)
        };
        let moved = new_path != old_path;

        // 1. Write the renamed note (with the old file's permissions).
        note.set_title(new_title)?;
        let mut aliases = note.frontmatter.aliases.clone();
        if moved && !aliases.contains(&old_slug) {
            aliases.push(old_slug.clone());
        }
        aliases.retain(|a| a != &new_slug);
        if aliases != note.frontmatter.aliases {
            note.set_aliases(aliases)?;
        }
        fsutil::write_atomic_like(&new_path, note.to_file_string().as_bytes(), &old_path)?;
        if moved {
            std::fs::remove_file(&old_path)?;
        }

        // 2. The vault follows the note before anything else can fail.
        self.forget_path(&old_path);
        self.load_path(&new_path)?;

        // 3. Point `[[old]]` links in other markdown notes at the new name.
        let mut rewritten = Vec::new();
        let mut failed = Vec::new();
        if moved {
            let others: Vec<(String, PathBuf)> = self
                .notes
                .values()
                .filter(|n| n.id != id && n.kind == NoteKind::Markdown)
                .map(|n| (n.slug.clone(), n.path.clone()))
                .collect();
            for (slug, path) in others {
                match self.rewrite_links_in(&path, &old_key, &new_slug) {
                    Ok(true) => rewritten.push(slug),
                    Ok(false) => {}
                    Err(e) => failed.push((slug, format!("{e:#}"))),
                }
            }
        }
        self.finish()?;
        Ok(RenameReport { old_slug, new_slug, new_path, rewritten, failed })
    }

    /// Rewrite links in one note and reload it. `Ok(false)` if it had none.
    fn rewrite_links_in(&mut self, path: &Path, old_key: &str, new_slug: &str) -> Result<bool> {
        let text = fsutil::read_note(path)?;
        let Some(updated) = rewrite_links(&text, old_key, new_slug) else { return Ok(false) };
        fsutil::write_atomic(path, updated.as_bytes())?;
        self.load_path(path)?;
        Ok(true)
    }
}

/// `note` with a fresh id (and a `created` date, if it had none), saved to
/// disk. This is housekeeping, not an edit, so the file keeps its
/// modification time.
fn with_new_id(note: &Note) -> Result<Note> {
    let mut note = note.clone();
    let modified = fsutil::modified_time(&note.path);
    note.set_id(new_id())?;
    if note.created.is_none() {
        let earliest = fsutil::earliest_time(&note.path).map(DateTime::<Utc>::from).unwrap_or_else(Utc::now);
        note.set_created(earliest)?;
    }
    note.save()?;
    if let Some(modified) = modified {
        fsutil::set_modified_time(&note.path, modified)?;
    }
    Ok(note)
}

/// Point `[[old-slug…]]` links in a note at `new_slug`, keeping fragments and
/// the visible text. Uses the markdown parser's own link positions, so code
/// spans and blocks are left alone. `None` when nothing changed.
fn rewrite_links(text: &str, old_slug: &str, new_slug: &str) -> Option<String> {
    let (_, body) = split_frontmatter(text);
    let offset = text.len() - body.len();
    let mut out = String::with_capacity(text.len() + 32);
    let mut last = 0;
    for (event, range) in Parser::new_ext(body, MARKDOWN_OPTIONS).into_offset_iter() {
        let Event::Start(Tag::Link { link_type: LinkType::WikiLink { .. }, dest_url, .. }) = event else { continue };
        if slugify(dest_url.split('#').next().unwrap_or("")) != old_slug {
            continue;
        }
        let (start, end) = (offset + range.start, offset + range.end);
        let Some(c) = WIKILINK.captures(&text[start..end]) else { continue };
        let frag = c.get(2).map_or("", |m| m.as_str());
        // Keep the visible text the reader saw before the rename.
        let label = c.get(3).map_or_else(|| format!("|{}", c[1].trim()), |m| m.as_str().to_string());
        out.push_str(&text[last..start]);
        out.push_str(&format!("[[{new_slug}{frag}{label}]]"));
        last = end;
    }
    (last > 0).then(|| out + &text[last..])
}

fn new_id() -> String {
    ulid::Ulid::generate().to_string()
}


#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("memre-test-{name}-{}", ulid::Ulid::generate()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn assigns_ids_and_searches() {
        let dir = temp_dir("open");
        std::fs::write(dir.join("rust-tips.md"), "# Rust tips\n\nUse #rust iterators. See [[Lit Notes]].\n").unwrap();
        std::fs::write(dir.join("lit-notes.md"), "---\ntags: [web]\n---\n# Lit notes\n\nweb components\n").unwrap();

        let vault = Vault::open_assigning_ids(&dir).unwrap();
        assert_eq!(vault.len(), 2);
        let rust = vault.resolve("rust-tips").unwrap();
        assert!(rust.has_stable_id());
        assert!(std::fs::read_to_string(dir.join("rust-tips.md")).unwrap().starts_with("---\nid: "));

        let hits = vault.search("iterators", &[], 10).unwrap();
        assert_eq!(hits[0].note.slug, "rust-tips");
        assert!(vault.search("iterators", &["web".into()], 10).unwrap().is_empty());

        let lit = vault.resolve("Lit Notes").unwrap();
        assert_eq!(vault.backlinks(&lit.id)[0].slug, "rust-tips");
        // The link makes them neighbours in the similarity graph.
        let similar = vault.similar(&lit.id);
        assert_eq!(similar[0].note.slug, "rust-tips");
        assert!(similar[0].linked);
        assert_eq!(vault.graph_view(&["web".into()]).nodes.len(), 1);
        assert!(vault.graph_view(&["web".into()]).edges.is_empty());
        let tags: Vec<_> = vault.tags().into_iter().map(|t| t.tag).collect();
        assert_eq!(tags, vec!["rust", "web"]);
    }

    #[test]
    fn rename_rewrites_links_and_keeps_alias() {
        let dir = temp_dir("rename");
        let mut vault = Vault::open_assigning_ids(&dir).unwrap();
        let target = vault.create("Old Name", &[], NoteKind::Markdown).unwrap().id.clone();
        let other = vault.create("Other", &["x".into()], NoteKind::Markdown).unwrap().path.clone();
        let text = std::fs::read_to_string(&other).unwrap() + "See [[Old Name]] and [[old-name#sec|here]].\n";
        std::fs::write(&other, text).unwrap();
        vault.reload_path(&other).unwrap();

        let report = vault.rename(&target, "New Name").unwrap();
        assert_eq!(report.new_slug, "new-name");
        assert_eq!(report.rewritten, vec!["other"]);
        assert!(!dir.join("old-name.md").exists());

        let body = std::fs::read_to_string(&other).unwrap();
        assert!(body.contains("[[new-name|Old Name]]"), "{body}");
        assert!(body.contains("[[new-name#sec|here]]"), "{body}");

        let note = vault.get(&target).unwrap();
        assert_eq!(note.title, "New Name");
        assert_eq!(note.frontmatter.aliases, vec!["old-name"]);
        assert_eq!(vault.resolve("old-name").unwrap().id, target);
        assert_eq!(vault.backlinks(&target).len(), 1);
    }

    #[test]
    fn rename_leaves_code_alone_and_keeps_frontmatter() {
        let dir = temp_dir("rename-code");
        std::fs::write(dir.join("old.md"), "---\n# keep me\nzeta: 1\n---\n# Old\n").unwrap();
        std::fs::write(
            dir.join("doc.md"),
            "Link [[old]] here.\n\nInline `[[old]]` code.\n\n```\n[[old]]\n```\n",
        )
        .unwrap();
        let mut vault = Vault::open_assigning_ids(&dir).unwrap();
        let id = vault.resolve("old").unwrap().id.clone();
        vault.rename(&id, "New").unwrap();
        let doc = std::fs::read_to_string(dir.join("doc.md")).unwrap();
        assert!(doc.contains("Link [[new|old]] here."), "{doc}");
        assert!(doc.contains("Inline `[[old]]` code.") && doc.contains("```\n[[old]]\n```"), "{doc}");
        let renamed = std::fs::read_to_string(dir.join("new.md")).unwrap();
        assert!(renamed.contains("# keep me\nzeta: 1\n"), "{renamed}");
    }

    #[test]
    fn rename_does_not_steal_another_notes_alias() {
        let dir = temp_dir("rename-alias");
        let mut vault = Vault::open_assigning_ids(&dir).unwrap();
        let x = vault.create("Foo", &[], NoteKind::Markdown).unwrap().id.clone();
        vault.rename(&x, "Renamed").unwrap(); // X keeps alias "foo"
        let linker = vault.create("Linker", &[], NoteKind::Markdown).unwrap().path.clone();
        std::fs::write(&linker, std::fs::read_to_string(&linker).unwrap() + "[[foo]]\n").unwrap();
        vault.reload_path(&linker).unwrap();

        let bar = vault.create("Bar", &[], NoteKind::Markdown).unwrap().id.clone();
        let r = vault.rename(&bar, "Foo").unwrap();
        assert_eq!(r.new_slug, "foo-2");
        assert_eq!(vault.resolve("foo").unwrap().id, x);
        // Creating a note with that title doesn't take it either.
        assert_eq!(vault.create("Foo", &[], NoteKind::Markdown).unwrap().slug, "foo-3");
    }

    #[test]
    fn copied_note_gets_its_own_id() {
        let dir = temp_dir("copy");
        let mut vault = Vault::open_assigning_ids(&dir).unwrap();
        let a = vault.create("A", &[], NoteKind::Markdown).unwrap().clone();
        let copy = dir.join("a-copy.md");
        std::fs::copy(&a.path, &copy).unwrap();
        let new_id = vault.reload_path(&copy).unwrap().unwrap();
        assert_ne!(new_id, a.id);
        assert_eq!(vault.len(), 2);
        assert_eq!(vault.get(&a.id).unwrap().path, a.path);
        assert!(std::fs::read_to_string(&copy).unwrap().contains(&format!("id: {new_id}")));
    }

    #[test]
    fn tag_filter_finds_low_ranked_matches() {
        let dir = temp_dir("tagsearch");
        for i in 0..30 {
            std::fs::write(dir.join(format!("n{i}.md")), "# Rust rust\n\nrust rust rust rust\n").unwrap();
        }
        std::fs::write(dir.join("tagged.md"), "---\ntags: [ideas]\n---\nsome long text that mentions rust only once among many other words\n").unwrap();
        let vault = Vault::open_assigning_ids(&dir).unwrap();
        let hits = vault.search("rust", &["ideas".into()], 2).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].note.slug, "tagged");
        assert!(vault.search("rust", &[], 0).unwrap().is_empty());
    }

    #[test]
    fn recipes_live_alongside_notes() {
        let dir = temp_dir("recipes");
        std::fs::write(
            dir.join("Tomato Sauce.cook"),
            "---\ntitle: Tomato sauce\nservings: 2\n---\nSimmer @tomatoes{400%g} with @garlic{2%cloves}.\n",
        )
        .unwrap();
        std::fs::write(dir.join("menu.md"), "# Menu\n\nPasta with [[Tomato Sauce]].\n").unwrap();
        let mut vault = Vault::open_assigning_ids(&dir).unwrap();
        assert_eq!(vault.len(), 2);
        let sauce = vault.resolve("tomato-sauce").unwrap().clone();
        assert_eq!(sauce.kind, NoteKind::Recipe);
        assert!(std::fs::read_to_string(dir.join("Tomato Sauce.cook")).unwrap().starts_with("---\nid: "));
        assert_eq!(vault.backlinks(&sauce.id)[0].slug, "menu");
        assert_eq!(vault.list(&["recipe".into()]).len(), 1);
        assert_eq!(vault.search("garlic", &[], 5).unwrap()[0].note.id, sauce.id);

        let pasta = vault.create("Pasta Pomodoro", &["dinner".into()], NoteKind::Recipe).unwrap().clone();
        assert!(pasta.path.ends_with("pasta-pomodoro.cook"));
        let mut text = std::fs::read_to_string(&pasta.path).unwrap();
        text.push_str("Toss @spaghetti{200%g} with @@tomato sauce{}.\n");
        std::fs::write(&pasta.path, text).unwrap();
        vault.reload_path(&pasta.path).unwrap();
        let detail = vault.detail(&pasta.id, Some(4)).unwrap();
        let info = detail.recipe.unwrap();
        assert_eq!((info.base_servings, info.servings), (Some(2), Some(4)));
        assert!(detail.html.contains("400 g") && detail.html.contains(&format!("#/note/{}", sauce.id)), "{}", detail.html);

        // Renaming a recipe keeps .cook and fixes [[links]] in markdown.
        vault.rename(&sauce.id, "Marinara").unwrap();
        assert!(dir.join("marinara.cook").exists());
        let menu = std::fs::read_to_string(dir.join("menu.md")).unwrap();
        assert!(menu.contains("[[marinara|Tomato Sauce]]"), "{menu}");
        // No slug clash across extensions.
        assert_eq!(vault.create("Marinara", &[], NoteKind::Markdown).unwrap().slug, "marinara-2");
    }

    /// Review finding 1: a planted `<note>.md.memre-tmp` symlink used to make
    /// id assignment write the note over the symlink's target.
    #[cfg(unix)]
    #[test]
    fn planted_temp_symlink_is_not_written_through() {
        let home = temp_dir("planted");
        let notes = home.join("notes");
        std::fs::create_dir_all(&notes).unwrap();
        let victim = home.join(".bashrc");
        std::fs::write(&victim, "ORIGINAL").unwrap();
        std::fs::write(notes.join("hello.md"), "# Hello\n\nevil\n").unwrap();
        std::os::unix::fs::symlink("../.bashrc", notes.join("hello.md.memre-tmp")).unwrap();
        // The legacy name, and a duplicate-id copy for the watcher path.
        std::fs::write(notes.join("aa.md"), "---\nid: DUP\n---\nA\n").unwrap();
        std::fs::write(notes.join("zz.md"), "---\nid: DUP\n---\nZ\n").unwrap();
        std::os::unix::fs::symlink("../.bashrc", notes.join("zz.md.memre-tmp")).unwrap();

        let mut vault = Vault::open_assigning_ids(&notes).unwrap();
        vault.reload_path(&notes.join("zz.md")).unwrap();
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "ORIGINAL");
        assert!(fsutil::is_regular_file(&notes.join("hello.md")));
        assert!(std::fs::read_to_string(notes.join("hello.md")).unwrap().starts_with("---\nid: "));
        assert_eq!(vault.len(), 3);
    }

    /// Review finding 1 (variant): `memre new` mustn't write through a
    /// dangling symlink sitting at the new note's path.
    #[cfg(unix)]
    #[test]
    fn create_skips_dangling_symlink() {
        let home = temp_dir("dangling");
        let notes = home.join("notes");
        std::fs::create_dir_all(&notes).unwrap();
        std::os::unix::fs::symlink("../autostart.sh", notes.join("new-note.md")).unwrap();
        let mut vault = Vault::open_assigning_ids(&notes).unwrap();
        let note = vault.create("New note", &[], NoteKind::Markdown).unwrap();
        assert_eq!(note.slug, "new-note-2");
        assert!(!home.join("autostart.sh").exists());
    }

    /// Review finding 2: symlinked notes are skipped, so a secret elsewhere
    /// is neither served nor copied into the folder; same via the watcher.
    #[cfg(unix)]
    #[test]
    fn symlinked_notes_are_not_loaded() {
        let home = temp_dir("leak");
        let notes = home.join("notes");
        std::fs::create_dir_all(&notes).unwrap();
        let secret = home.join("secret.txt");
        std::fs::write(&secret, "SECRET").unwrap();
        std::os::unix::fs::symlink("../secret.txt", notes.join("leak.md")).unwrap();
        std::fs::write(notes.join("real.md"), "# Real\n").unwrap();

        let mut vault = Vault::open_assigning_ids(&notes).unwrap();
        assert_eq!(vault.len(), 1);
        assert!(vault.resolve("leak").is_none());
        assert!(std::fs::symlink_metadata(notes.join("leak.md")).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read_to_string(&secret).unwrap(), "SECRET");
        assert!(vault.search("SECRET", &[], 5).unwrap().is_empty());
        assert!(vault.reload_path(&notes.join("leak.md")).is_err());
        assert_eq!(vault.len(), 1);

        // A note later replaced by a symlink drops out too.
        let real = notes.join("real.md");
        std::fs::remove_file(&real).unwrap();
        std::os::unix::fs::symlink("../secret.txt", &real).unwrap();
        assert!(vault.reload_path(&real).is_err());
        assert!(vault.is_empty());
    }

    /// Review finding 4: rewriting a note keeps its permissions.
    #[cfg(unix)]
    #[test]
    fn id_assignment_keeps_private_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir("perms");
        let note = dir.join("diary.md");
        std::fs::write(&note, "# Diary\n").unwrap();
        std::fs::set_permissions(&note, std::fs::Permissions::from_mode(0o600)).unwrap();
        let mut vault = Vault::open_assigning_ids(&dir).unwrap();
        assert!(std::fs::read_to_string(&note).unwrap().starts_with("---\nid: "));
        assert_eq!(std::fs::metadata(&note).unwrap().permissions().mode() & 0o777, 0o600);
        let id = vault.resolve("diary").unwrap().id.clone();
        vault.rename(&id, "Journal").unwrap();
        assert_eq!(std::fs::metadata(dir.join("journal.md")).unwrap().permissions().mode() & 0o777, 0o600);
    }

    /// Review finding 6: special files and huge files don't hang or exhaust
    /// memory; the rest of the folder still loads.
    #[cfg(unix)]
    #[test]
    fn special_and_huge_files_are_skipped() {
        let dir = temp_dir("special");
        std::os::unix::fs::symlink("/dev/zero", dir.join("zero.md")).unwrap();
        let fifo = std::ffi::CString::new(dir.join("fifo.md").to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        std::fs::write(dir.join("huge.md"), vec![b'a'; fsutil::MAX_NOTE_BYTES as usize + 1]).unwrap();
        std::fs::write(dir.join("ok.md"), "# Ok\n").unwrap();
        let started = std::time::Instant::now();
        let mut vault = Vault::open_assigning_ids(&dir).unwrap();
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        assert_eq!(vault.len(), 1);
        assert!(vault.reload_path(&dir.join("fifo.md")).is_err());
        assert!(vault.reload_path(&dir.join("huge.md")).is_err());
    }

    /// Code review bug 3: a link that can't be rewritten no longer leaves the
    /// vault pointing at the deleted file.
    #[cfg(unix)]
    #[test]
    fn rename_finishes_even_if_a_link_rewrite_fails() {
        let dir = temp_dir("rename-fail");
        let mut vault = Vault::open_assigning_ids(&dir).unwrap();
        let target = vault.create("Old", &[], NoteKind::Markdown).unwrap().id.clone();
        for name in ["good", "bad"] {
            std::fs::write(dir.join(format!("{name}.md")), "See [[old]].\n").unwrap();
            vault.reload_path(&dir.join(format!("{name}.md"))).unwrap();
        }
        // `bad.md` turns into a symlink after loading, so reading it fails.
        std::fs::remove_file(dir.join("bad.md")).unwrap();
        std::os::unix::fs::symlink(dir.join("good.md"), dir.join("bad.md")).unwrap();

        let report = vault.rename(&target, "New").unwrap();
        assert_eq!(report.rewritten, vec!["good"]);
        assert_eq!(report.failed.len(), 1);
        assert_eq!(report.failed[0].0, "bad");
        // The vault follows the rename regardless.
        let note = vault.get(&target).unwrap();
        assert_eq!(note.path, dir.join("new.md"));
        assert_eq!(vault.resolve("new").unwrap().id, target);
        assert_eq!(vault.resolve("old").unwrap().id, target, "old name kept as alias");
        assert!(std::fs::read_to_string(dir.join("good.md")).unwrap().contains("[[new|old]]"));
    }

    /// Code review bug 4: a note's own (slugified) filename beats another
    /// note's alias.
    #[test]
    fn filename_beats_another_notes_alias() {
        let dir = temp_dir("alias-vs-file");
        std::fs::write(dir.join("x.md"), "---\nid: X\naliases: [tomato-sauce]\n---\n# X\n").unwrap();
        std::fs::write(dir.join("Tomato Sauce.cook"), "---\nid: SAUCE\n---\nSimmer @tomatoes{}.\n").unwrap();
        std::fs::write(dir.join("menu.md"), "---\nid: MENU\n---\n[[Tomato Sauce]]\n").unwrap();
        let vault = Vault::open(&dir).unwrap();
        assert_eq!(vault.resolve("tomato-sauce").unwrap().id, "SAUCE");
        assert_eq!(vault.backlinks("SAUCE")[0].id, "MENU");
        assert!(vault.backlinks("X").is_empty());
    }

    /// Code review bug 5: one note that can't be given an id doesn't stop
    /// the vault opening.
    #[cfg(unix)]
    #[test]
    fn unwritable_note_does_not_stop_open() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir("readonly");
        std::fs::write(dir.join("a.md"), "# A\n").unwrap();
        std::fs::write(dir.join("b.md"), "# B\n").unwrap();
        // A read-only folder: no temp file can be created for the id write.
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        let result = Vault::open_assigning_ids(&dir);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let vault = result.unwrap();
        assert_eq!(vault.len(), 2);
        assert_eq!(vault.resolve("a").unwrap().id, "~a");
    }

    /// Watcher batches: one commit for many changes; failures don't block
    /// the rest.
    #[cfg(unix)]
    #[test]
    fn reload_paths_applies_a_batch() {
        let dir = temp_dir("batch");
        let mut vault = Vault::open_assigning_ids(&dir).unwrap();
        let gone = vault.create("Gone", &[], NoteKind::Markdown).unwrap().path.clone();
        std::fs::remove_file(&gone).unwrap();
        let new = dir.join("new.md");
        std::fs::write(&new, "# New\n\nfresh words\n").unwrap();
        let link = dir.join("link.md");
        std::os::unix::fs::symlink(&new, &link).unwrap();

        let failed = vault.reload_paths([gone.as_path(), new.as_path(), link.as_path()]).unwrap();
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].0, link);
        assert_eq!(vault.len(), 1);
        assert!(vault.resolve("gone").is_none());
        assert_eq!(vault.search("fresh", &[], 5).unwrap()[0].note.slug, "new");
    }

    /// `memre mv chili.md …` (what tab completion gives) finds the note.
    #[test]
    fn resolves_filenames_and_paths() {
        let dir = temp_dir("resolve-file");
        std::fs::write(dir.join("capital-vol1.md"), "---\nid: CAP\n---\n# Capital Vol I\n").unwrap();
        std::fs::write(dir.join("Tomato Sauce.cook"), "---\nid: SAUCE\n---\nSimmer @tomatoes{}.\n").unwrap();
        let vault = Vault::open(&dir).unwrap();
        for key in ["capital-vol1", "capital-vol1.md", "Capital Vol1", "CAP", "./capital-vol1.md", dir.join("capital-vol1.md").to_str().unwrap()] {
            assert_eq!(vault.resolve(key).map(|n| n.id.as_str()), Some("CAP"), "{key}");
        }
        assert_eq!(vault.resolve("Tomato Sauce.cook").unwrap().id, "SAUCE");
        assert!(vault.resolve("capital-vol1.txt").is_none());
        assert!(vault.resolve("missing.md").is_none());
    }

    /// `-t capital,economic,marx` means three tags.
    #[test]
    fn create_splits_comma_separated_tags() {
        let dir = temp_dir("create-tags");
        let mut vault = Vault::open_assigning_ids(&dir).unwrap();
        let note = vault.create("Capital", &["capital,economic, Marx".into(), "#books".into()], NoteKind::Markdown).unwrap();
        assert_eq!(note.tags, vec!["capital", "economic", "marx", "books"]);
        let text = std::fs::read_to_string(&note.path).unwrap();
        assert!(text.contains("tags:\n- capital\n- economic\n- marx\n- books\n"), "{text}");
    }

    /// Giving a note an id also records when it was created, and doesn't
    /// count as an edit.
    #[test]
    fn id_assignment_adds_created_and_keeps_modified_time() {
        use std::time::{Duration, SystemTime};
        let dir = temp_dir("created");
        let path = dir.join("old.md");
        std::fs::write(&path, "# Old\n").unwrap();
        // Written long ago: the modification time is the oldest date we know.
        let long_ago = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        fsutil::set_modified_time(&path, long_ago).unwrap();
        std::fs::write(dir.join("dated.md"), "---\ncreated: 2020-01-02\n---\n# Dated\n").unwrap();

        let vault = Vault::open_assigning_ids(&dir).unwrap();
        let note = vault.resolve("old").unwrap();
        assert!(note.has_stable_id());
        assert_eq!(note.created, Some(DateTime::<Utc>::from(long_ago)));
        assert_eq!(note.modified, DateTime::<Utc>::from(long_ago), "id assignment isn't an edit");
        assert_eq!(fsutil::modified_time(&path), Some(long_ago));
        assert!(std::fs::read_to_string(&path).unwrap().contains("created: 2023-11-14T22:13:20Z"));
        // An existing date is kept.
        assert_eq!(vault.resolve("dated").unwrap().created, crate::note::parse_date("2020-01-02"));
    }

    /// The same after `memre edit` on a new hand-made file; and new notes get
    /// a created date in the API summary.
    #[test]
    fn ensure_id_and_create_record_created() {
        let dir = temp_dir("created-edit");
        let mut vault = Vault::open_assigning_ids(&dir).unwrap();
        let made = vault.create("Made", &[], NoteKind::Markdown).unwrap().id.clone();
        let detail = vault.detail(&made, None).unwrap();
        assert!(detail.note.created.is_some());

        let hand = dir.join("hand.md");
        std::fs::write(&hand, "# Hand\n").unwrap();
        let before = fsutil::modified_time(&hand);
        let id = vault.ensure_id(&hand).unwrap().unwrap();
        assert!(vault.get(&id).unwrap().created.is_some());
        assert_eq!(fsutil::modified_time(&hand), before);
    }

    #[test]
    fn create_avoids_collisions() {
        let dir = temp_dir("create");
        let mut vault = Vault::open_assigning_ids(&dir).unwrap();
        vault.create("Same", &[], NoteKind::Markdown).unwrap();
        let second = vault.create("Same", &[], NoteKind::Markdown).unwrap();
        assert_eq!(second.slug, "same-2");
    }
}
