//! The notes directory and everything derived from it.

use crate::note::{Frontmatter, MARKDOWN_OPTIONS, Note, split_frontmatter};
use crate::search::SearchIndex;
use crate::similarity::{self, Edge, Graph, Params};
use pulldown_cmark::{Event, LinkType, Parser, Tag};
use crate::slug::{normalize_tag, slugify};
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
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct RenameReport {
    pub old_slug: String,
    pub new_slug: String,
    pub new_path: PathBuf,
    /// Slugs of notes whose `[[links]]` were rewritten.
    pub rewritten: Vec<String>,
}

pub struct Vault {
    root: PathBuf,
    notes: HashMap<String, Note>,
    path_ids: HashMap<PathBuf, String>,
    /// slug or alias → id. Real slugs win over aliases.
    slugs: HashMap<String, String>,
    search: SearchIndex,
    params: Params,
    /// Rebuilt on first use after any change.
    graph: Mutex<Option<Arc<Graph>>>,
}

static WIKILINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[\[([^\]|#]+)(#[^\]|]*)?(\|[^\]]*)?\]\]").unwrap());

impl Vault {
    /// Load every note in `root`. With `assign_ids`, notes without an `id`
    /// (or with a duplicate one, e.g. a copied file) get a fresh one written
    /// to their frontmatter.
    pub fn open(root: &Path, assign_ids: bool) -> Result<Vault> {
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
                note.set_id(new_id())?;
                note.save()?;
            } else if duplicate {
                eprintln!("memre: {} reuses id {}; skipping", path.display(), note.id);
                continue;
            }
            vault.insert(note)?;
        }
        vault.search.commit()?;
        vault.rebuild_slugs();
        Ok(vault)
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

    /// Top-level, visible `*.md` files only.
    pub fn is_note_path(&self, path: &Path) -> bool {
        path.parent() == Some(self.root.as_path())
            && path.extension().is_some_and(|e| e == "md")
            && !path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with('.'))
    }

    fn insert(&mut self, note: Note) -> Result<()> {
        self.search.upsert(&note)?;
        self.path_ids.insert(note.path.clone(), note.id.clone());
        self.notes.insert(note.id.clone(), note);
        Ok(())
    }

    fn rebuild_slugs(&mut self) {
        *self.graph.get_mut().unwrap() = None;
        self.slugs.clear();
        for note in self.notes.values() {
            for alias in &note.frontmatter.aliases {
                self.slugs.entry(slugify(alias)).or_insert_with(|| note.id.clone());
            }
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

    pub fn remove_path(&mut self, path: &Path) -> Result<()> {
        self.forget_path(path);
        self.finish()
    }

    /// Read one file into the vault. The search index and slug map aren't
    /// updated until [`finish`](Self::finish), so batches stay cheap.
    fn load_path(&mut self, path: &Path) -> Result<Option<String>> {
        if !path.exists() {
            self.forget_path(path);
            return Ok(None);
        }
        let mut note = Note::load(path)?;
        if let Some(existing) = self.notes.get(&note.id)
            && existing.path != note.path
        {
            if existing.path.exists() {
                // A copy of another note (`cp a.md b.md`): give it its own id.
                note.set_id(new_id())?;
                note.save()?;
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

    /// Find a note by id, slug, alias or title.
    pub fn resolve(&self, key: &str) -> Option<&Note> {
        self.notes
            .get(key)
            .or_else(|| self.slugs.get(key).and_then(|id| self.notes.get(id)))
            .or_else(|| self.slugs.get(&slugify(key)).and_then(|id| self.notes.get(id)))
    }

    fn summary(&self, note: &Note) -> NoteSummary {
        NoteSummary {
            id: note.id.clone(),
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

    pub fn detail(&self, id: &str) -> Option<NoteDetail> {
        let note = self.notes.get(id)?;
        let resolve = |slug: &str| self.slugs.get(slug).cloned();
        Some(NoteDetail {
            note: self.summary(note),
            aliases: note.frontmatter.aliases.clone(),
            html: note.render_html(resolve),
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

    pub fn set_params(&mut self, params: Params) {
        self.params = params;
        *self.graph.get_mut().unwrap() = None;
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
    fn unused_path(&self, base_slug: &str, owner: Option<&str>) -> (String, PathBuf) {
        let taken = |slug: &str| {
            self.root.join(format!("{slug}.md")).exists()
                || self.slugs.get(slug).is_some_and(|id| Some(id.as_str()) != owner)
        };
        let mut slug = base_slug.to_string();
        let mut n = 2;
        while taken(&slug) {
            slug = format!("{base_slug}-{n}");
            n += 1;
        }
        let path = self.root.join(format!("{slug}.md"));
        (slug, path)
    }

    /// Create `<slug>.md` with frontmatter and an `# Title` heading.
    pub fn create(&mut self, title: &str, tags: &[String]) -> Result<&Note> {
        let (_, path) = self.unused_path(&slugify(title), None);
        let frontmatter = Frontmatter {
            id: Some(new_id()),
            tags: tags.iter().map(|t| normalize_tag(t)).filter(|t| !t.is_empty()).collect(),
            created: Some(Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)),
            ..Default::default()
        };
        let yaml = serde_yaml_ng::to_string(&frontmatter)?;
        std::fs::write(&path, format!("---\n{yaml}---\n\n# {title}\n\n"))?;
        let id = self.reload_path(&path)?.expect("just written");
        Ok(&self.notes[&id])
    }

    /// Give the note at `path` a stable id if it lacks one.
    pub fn ensure_id(&mut self, path: &Path) -> Result<Option<String>> {
        let mut note = Note::load(path)?;
        if !note.has_stable_id() {
            note.set_id(new_id())?;
            note.save()?;
        }
        self.reload_path(path)
    }

    /// Rename a note to the slug of `new_title`, set its title, remember the
    /// old slug as an alias and rewrite `[[old-slug]]` links in other notes.
    pub fn rename(&mut self, id: &str, new_title: &str) -> Result<RenameReport> {
        let Some(note) = self.notes.get(id) else { bail!("no note with id {id}") };
        if !note.has_stable_id() {
            bail!("{} has no id yet; run `memre index` first", note.path.display());
        }
        let mut note = Note::load(&note.path)?;
        let old_slug = note.slug.clone();
        let old_path = note.path.clone();
        let target = slugify(new_title);
        let (new_slug, new_path) =
            if target == old_slug { (old_slug.clone(), old_path.clone()) } else { self.unused_path(&target, Some(id)) };

        note.set_title(new_title)?;
        let mut aliases = note.frontmatter.aliases.clone();
        if new_slug != old_slug && !aliases.contains(&old_slug) {
            aliases.push(old_slug.clone());
        }
        aliases.retain(|a| a != &new_slug);
        if aliases != note.frontmatter.aliases {
            note.set_aliases(aliases)?;
        }
        note.path = new_path.clone();
        note.save()?;
        if new_path != old_path {
            std::fs::remove_file(&old_path)?;
        }

        let mut rewritten = Vec::new();
        if new_slug != old_slug {
            let others: Vec<PathBuf> =
                self.notes.values().filter(|n| n.id != id).map(|n| n.path.clone()).collect();
            for path in others {
                let text = std::fs::read_to_string(&path)?;
                if let Some(updated) = rewrite_links(&text, &old_slug, &new_slug) {
                    std::fs::write(&path, updated)?;
                    rewritten.push(path.file_stem().unwrap().to_string_lossy().into_owned());
                    self.load_path(&path)?;
                }
            }
        }
        self.forget_path(&old_path);
        self.load_path(&new_path)?;
        self.finish()?;
        Ok(RenameReport { old_slug, new_slug, new_path, rewritten })
    }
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

        let vault = Vault::open(&dir, true).unwrap();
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
        let mut vault = Vault::open(&dir, true).unwrap();
        let target = vault.create("Old Name", &[]).unwrap().id.clone();
        let other = vault.create("Other", &["x".into()]).unwrap().path.clone();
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
        let mut vault = Vault::open(&dir, true).unwrap();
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
        let mut vault = Vault::open(&dir, true).unwrap();
        let x = vault.create("Foo", &[]).unwrap().id.clone();
        vault.rename(&x, "Renamed").unwrap(); // X keeps alias "foo"
        let linker = vault.create("Linker", &[]).unwrap().path.clone();
        std::fs::write(&linker, std::fs::read_to_string(&linker).unwrap() + "[[foo]]\n").unwrap();
        vault.reload_path(&linker).unwrap();

        let bar = vault.create("Bar", &[]).unwrap().id.clone();
        let r = vault.rename(&bar, "Foo").unwrap();
        assert_eq!(r.new_slug, "foo-2");
        assert_eq!(vault.resolve("foo").unwrap().id, x);
        // Creating a note with that title doesn't take it either.
        assert_eq!(vault.create("Foo", &[]).unwrap().slug, "foo-3");
    }

    #[test]
    fn copied_note_gets_its_own_id() {
        let dir = temp_dir("copy");
        let mut vault = Vault::open(&dir, true).unwrap();
        let a = vault.create("A", &[]).unwrap().clone();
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
        let vault = Vault::open(&dir, true).unwrap();
        let hits = vault.search("rust", &["ideas".into()], 2).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].note.slug, "tagged");
        assert!(vault.search("rust", &[], 0).unwrap().is_empty());
    }

    #[test]
    fn create_avoids_collisions() {
        let dir = temp_dir("create");
        let mut vault = Vault::open(&dir, true).unwrap();
        vault.create("Same", &[]).unwrap();
        let second = vault.create("Same", &[]).unwrap();
        assert_eq!(second.slug, "same-2");
    }
}
