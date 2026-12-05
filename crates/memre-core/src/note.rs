use crate::slug::{normalize_tag, slugify, split_tag_list};
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, SecondsFormat, TimeZone, Utc};
use pulldown_cmark::{CowStr, Event, LinkType, Options, Parser, Tag, TagEnd};
use regex::Regex;
use serde::{Deserialize, Deserializer, Serialize};
use serde_yaml_ng::Value;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

/// YAML frontmatter. Keys memre doesn't know about are kept in `extra` and
/// written back unchanged.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Frontmatter {
    /// Stable identity: survives renames, used in URLs.
    #[serde(default, deserialize_with = "opt_scalar", skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, deserialize_with = "opt_scalar", skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, deserialize_with = "string_or_list", skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Previous slugs. `[[old-slug]]` still resolves to this note.
    #[serde(default, deserialize_with = "string_or_list", skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    #[serde(default, deserialize_with = "opt_scalar", skip_serializing_if = "Option::is_none")]
    pub created: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml_ng::Value>,
}

/// A YAML scalar as text, so `title: 1984` or `tags: [2024]` don't make the
/// whole note unreadable.
fn scalar_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Tagged(t) => scalar_string(&t.value),
        _ => None,
    }
}

fn opt_scalar<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(scalar_string(&Value::deserialize(d)?))
}

/// Accept `tags: [a, b]`, `tags: a, b`, `tags: a` or a list item holding
/// `a,b`, with any scalar values. Commas always separate entries.
fn string_or_list<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    let items: Vec<String> = match Value::deserialize(d)? {
        Value::Sequence(items) => items.iter().filter_map(scalar_string).collect(),
        other => scalar_string(&other).into_iter().collect(),
    };
    Ok(split_tag_list(items.iter().map(String::as_str)))
}

/// Replace (or with `None`, remove) one top-level key in YAML text, leaving
/// every other line, comment and the key order exactly as written. A new key
/// goes first when `prepend`, else last.
fn set_yaml_key(yaml: &str, key: &str, value: Option<&Value>, prepend: bool) -> Result<String> {
    let is_key_line = |l: &str| l.strip_prefix(key).is_some_and(|rest| rest.trim_start_matches([' ', '\t']).starts_with(':'));
    // Lines belonging to a key's value: indented, or a block list at column 0.
    let is_continuation = |l: &str| l.starts_with([' ', '\t']) || l.starts_with("- ") || l.trim_end() == "-";
    let rendered = match value {
        Some(v) => {
            let mut map = serde_yaml_ng::Mapping::new();
            map.insert(Value::String(key.to_string()), v.clone());
            serde_yaml_ng::to_string(&map)?
        }
        None => String::new(),
    };
    let lines: Vec<&str> = yaml.split_inclusive('\n').collect();
    Ok(match lines.iter().position(|l| is_key_line(l)) {
        Some(start) => {
            let end = start + 1 + lines[start + 1..].iter().take_while(|l| is_continuation(l)).count();
            format!("{}{rendered}{}", lines[..start].concat(), lines[end..].concat())
        }
        None if prepend => format!("{rendered}{yaml}"),
        None if yaml.is_empty() || yaml.ends_with('\n') => format!("{yaml}{rendered}"),
        None => format!("{yaml}\n{rendered}"),
    })
}

/// What kind of file a note is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum NoteKind {
    /// `*.md`
    Markdown,
    /// `*.cook`, a Cooklang recipe
    Recipe,
}

impl NoteKind {
    pub fn from_path(path: &Path) -> Option<NoteKind> {
        match path.extension()?.to_str()? {
            "md" => Some(NoteKind::Markdown),
            "cook" => Some(NoteKind::Recipe),
            _ => None,
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            NoteKind::Markdown => "md",
            NoteKind::Recipe => "cook",
        }
    }
}

/// Every recipe carries this tag, so recipes are easy to filter.
pub const RECIPE_TAG: &str = "recipe";

/// A parsed note file.
#[derive(Debug, Clone)]
pub struct Note {
    pub kind: NoteKind,
    /// The parsed recipe, for `.cook` files that parse.
    pub recipe: Option<cooklang::Recipe>,
    /// Why a `.cook` file didn't parse.
    pub recipe_error: Option<String>,
    /// Frontmatter `id`, or `~<slug>` for a file that hasn't been given one yet.
    pub id: String,
    /// File stem.
    pub slug: String,
    pub path: PathBuf,
    pub title: String,
    /// Frontmatter tags plus inline `#tags`, normalised and deduplicated.
    pub tags: Vec<String>,
    /// Slugified targets of `[[wikilinks]]`, in order of first appearance.
    pub links: Vec<String>,
    pub frontmatter: Frontmatter,
    /// The frontmatter as written (without `---` lines). Edits are spliced
    /// into this text so comments and formatting survive.
    raw_frontmatter: String,
    /// Markdown after the frontmatter, byte-for-byte.
    pub body: String,
    /// Body text with markup stripped, for indexing.
    pub plain_text: String,
    /// Last change to the file (its modification time). memre's own
    /// housekeeping, like adding an `id`, leaves it alone.
    pub modified: DateTime<Utc>,
    /// When the note was written: frontmatter `created`, if it's a date.
    pub created: Option<DateTime<Utc>>,
}

/// Read a `created:` value: an RFC 3339 timestamp (`2026-12-05T17:20:58Z`),
/// or a date (`2024-01-31`) or date and time without a zone, which mean
/// *local* time, as a person writing them by hand would. Anything else is
/// `None`.
pub fn parse_date(s: &str) -> Option<DateTime<Utc>> {
    let s = s.trim();
    if let Ok(t) = DateTime::parse_from_rfc3339(s) {
        return Some(t.with_timezone(&Utc));
    }
    let naive = ["%Y-%m-%dT%H:%M:%S", "%Y-%m-%d %H:%M:%S", "%Y-%m-%dT%H:%M", "%Y-%m-%d %H:%M"]
        .iter()
        .find_map(|f| NaiveDateTime::parse_from_str(s, f).ok())
        .or_else(|| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok().map(|d| d.and_hms_opt(0, 0, 0).unwrap()))?;
    // `earliest` resolves a clock change (an hour that happens twice).
    Local.from_local_datetime(&naive).earliest().map(|t| t.with_timezone(&Utc))
}

pub const MARKDOWN_OPTIONS: Options = Options::ENABLE_TABLES
    .union(Options::ENABLE_STRIKETHROUGH)
    .union(Options::ENABLE_TASKLISTS)
    .union(Options::ENABLE_FOOTNOTES)
    .union(Options::ENABLE_WIKILINKS);

static INLINE_TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"#([A-Za-z][\w/-]*)").unwrap());

/// `#fff`, `#c0ffee`, `#a1b2c3ff`: colours in prose, not tags. Hex-only words
/// without digits (`#add`, `#cafe`) are still tags, except repeated letters.
fn looks_like_hex_colour(tag: &str) -> bool {
    matches!(tag.len(), 3 | 4 | 6 | 8)
        && tag.chars().all(|c| c.is_ascii_hexdigit())
        && (tag.chars().any(|c| c.is_ascii_digit()) || tag.chars().collect::<HashSet<_>>().len() == 1)
}

/// What a sanitised note may contain: ammonia's defaults (no scripts, event
/// handlers or `javascript:` URLs) plus task-list checkboxes.
static SANITIZER: LazyLock<ammonia::Builder<'static>> = LazyLock::new(|| {
    let mut b = ammonia::Builder::default();
    b.add_tags(["input"])
        .add_tag_attributes("input", ["type", "checked", "disabled"])
        .add_tag_attributes("ol", ["start"])
        // Recipe markup (see recipe.rs); only these exact classes survive.
        .add_allowed_classes("span", ["ingredient", "cookware", "timer", "qty", "note"])
        .add_allowed_classes("ul", ["ingredients", "cookware-list"])
        .add_allowed_classes("ol", ["steps"])
        .add_allowed_classes("p", ["recipe-meta"])
        .attribute_filter(|element, attribute, value| match (element, attribute) {
            ("input", "type") if value != "checkbox" => None,
            _ => Some(value.into()),
        });
    b
});

/// Split `---\n yaml \n---\n body` into its parts. No frontmatter → empty yaml.
pub fn split_frontmatter(text: &str) -> (Option<&str>, &str) {
    let Some(rest) = text.strip_prefix("---\n").or_else(|| text.strip_prefix("---\r\n")) else {
        return (None, text);
    };
    let mut offset = 0;
    for line in rest.split_inclusive('\n') {
        let trimmed = line.trim_end();
        if trimmed == "---" || trimmed == "..." {
            return (Some(&rest[..offset]), &rest[offset + line.len()..]);
        }
        offset += line.len();
    }
    (None, text)
}

/// Normalised (lowercase, no `#`) tags, first occurrence kept.
fn unique_tags<'a>(tags: impl IntoIterator<Item = &'a String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for tag in tags.into_iter().map(|t| normalize_tag(t)) {
        if !tag.is_empty() && !out.contains(&tag) {
            out.push(tag);
        }
    }
    out
}

/// What one pass over a markdown body finds.
struct MarkdownScan {
    first_h1: Option<String>,
    inline_tags: Vec<String>,
    /// Slugified `[[wikilink]]` targets, in order of first appearance.
    links: Vec<String>,
    /// The text without markup, blocks on separate lines.
    plain_text: String,
}

fn scan_markdown(body: &str) -> MarkdownScan {
    let mut scan = MarkdownScan { first_h1: None, inline_tags: Vec::new(), links: Vec::new(), plain_text: String::new() };
    let mut in_first_h1 = false;
    let mut in_code_block = false;
    for (event, range) in Parser::new_ext(body, MARKDOWN_OPTIONS).into_offset_iter() {
        match event {
            Event::Start(Tag::Heading { level: pulldown_cmark::HeadingLevel::H1, .. }) if scan.first_h1.is_none() => {
                in_first_h1 = true;
                scan.first_h1 = Some(String::new());
            }
            Event::Start(Tag::CodeBlock(_)) => in_code_block = true,
            Event::Start(Tag::Link { link_type: LinkType::WikiLink { .. }, dest_url, .. }) => {
                let target = slugify(dest_url.split('#').next().unwrap_or(""));
                if !scan.links.contains(&target) {
                    scan.links.push(target);
                }
            }
            Event::Text(ref text) | Event::Code(ref text) => {
                if in_first_h1 {
                    scan.first_h1.as_mut().unwrap().push_str(text);
                }
                if !in_code_block && matches!(event, Event::Text(_)) {
                    scan.inline_tags.extend(inline_tags(body, text, range));
                }
                scan.plain_text.push_str(text);
            }
            Event::SoftBreak | Event::HardBreak => scan.plain_text.push(' '),
            // Separate blocks so words from adjacent blocks don't run together.
            Event::End(TagEnd::CodeBlock) => {
                in_code_block = false;
                scan.plain_text.push('\n');
            }
            Event::End(TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::Item | TagEnd::TableCell | TagEnd::BlockQuote(_)) => {
                in_first_h1 = false;
                scan.plain_text.push('\n');
            }
            _ => {}
        }
    }
    scan.first_h1 = scan.first_h1.filter(|h| !h.trim().is_empty());
    scan
}

/// `#tags` in one text event. A tag needs whitespace, `(` or the start of
/// the body before its `#` *in the source*, so `\#x`, `**b**#x` and
/// `&amp;#x` aren't tags; nor are hex colours.
fn inline_tags(body: &str, text: &str, range: std::ops::Range<usize>) -> Vec<String> {
    let source = &body[range.clone()];
    INLINE_TAG
        .captures_iter(text)
        .filter(|cap| {
            let at = cap.get(0).unwrap().start();
            let before = if source == text {
                body[..range.start + at].chars().last()
            } else if at == 0 && source.starts_with('#') {
                body[..range.start].chars().last()
            } else {
                text[..at].chars().last()
            };
            before.is_none_or(|c| c.is_whitespace() || c == '(') && !looks_like_hex_colour(&cap[1])
        })
        .map(|cap| cap[1].to_string())
        .collect()
}

impl Note {
    pub fn load(path: &Path) -> Result<Note> {
        let text = crate::fsutil::read_note(path)?;
        let modified = std::fs::symlink_metadata(path)
            .and_then(|m| m.modified())
            .map(DateTime::<Utc>::from)
            .unwrap_or_else(|_| Utc::now());
        Note::parse(path, &text, modified)
    }

    pub fn parse(path: &Path, text: &str, modified: DateTime<Utc>) -> Result<Note> {
        let (yaml, body) = split_frontmatter(text);
        let frontmatter: Frontmatter = match yaml {
            Some(y) if !y.trim().is_empty() => serde_yaml_ng::from_str(y)
                .with_context(|| format!("invalid frontmatter in {}", path.display()))?,
            _ => Frontmatter::default(),
        };
        let Some(slug) = path.file_stem().and_then(|s| s.to_str()).map(str::to_string) else {
            bail!("bad note filename {}", path.display());
        };
        let mut note = Note {
            kind: NoteKind::Markdown,
            recipe: None,
            recipe_error: None,
            id: frontmatter.id.clone().unwrap_or_else(|| format!("~{slug}")),
            title: frontmatter.title.clone().unwrap_or_default(),
            slug,
            path: path.to_path_buf(),
            tags: Vec::new(),
            links: Vec::new(),
            frontmatter,
            raw_frontmatter: yaml.unwrap_or("").to_string(),
            body: body.to_string(),
            plain_text: String::new(),
            modified,
            created: None,
        };
        note.created = note.frontmatter.created.as_deref().and_then(parse_date);
        match NoteKind::from_path(path) {
            Some(NoteKind::Recipe) => note.read_recipe(text),
            _ => note.read_markdown(),
        }
        if note.title.is_empty() {
            note.title = note.slug.clone();
        }
        Ok(note)
    }

    /// Title, tags, links and search text from a markdown body.
    fn read_markdown(&mut self) {
        let scan = scan_markdown(&self.body);
        self.tags = unique_tags(self.frontmatter.tags.iter().chain(&scan.inline_tags));
        if self.title.is_empty() {
            self.title = scan.first_h1.unwrap_or_default();
        }
        self.links = scan.links;
        self.plain_text = scan.plain_text;
    }

    /// The same from a `.cook` file. Cooklang owns `#` (cookware), so there
    /// are no inline tags; tags come from the metadata plus `recipe`.
    fn read_recipe(&mut self, text: &str) {
        self.kind = NoteKind::Recipe;
        match crate::recipe::parse(text) {
            Ok(recipe) => {
                let recipe_tags = crate::recipe::tags(&recipe);
                let recipe_tag = RECIPE_TAG.to_string();
                self.tags = unique_tags(self.frontmatter.tags.iter().chain(&recipe_tags).chain([&recipe_tag]));
                if self.title.is_empty() {
                    self.title = crate::recipe::title(&recipe).unwrap_or_default();
                }
                self.links = crate::recipe::links(&recipe);
                self.plain_text = crate::recipe::plain_text(&recipe);
                self.recipe = Some(recipe);
            }
            Err(error) => {
                self.tags = unique_tags(self.frontmatter.tags.iter().chain([&RECIPE_TAG.to_string()]));
                self.plain_text = self.body.clone();
                self.recipe_error = Some(error);
            }
        }
    }

    pub fn has_stable_id(&self) -> bool {
        self.frontmatter.id.is_some()
    }

    pub fn set_id(&mut self, id: String) -> Result<()> {
        self.raw_frontmatter = set_yaml_key(&self.raw_frontmatter, "id", Some(&Value::String(id.clone())), true)?;
        self.frontmatter.id = Some(id.clone());
        self.id = id;
        Ok(())
    }

    pub fn set_title(&mut self, title: &str) -> Result<()> {
        self.raw_frontmatter = set_yaml_key(&self.raw_frontmatter, "title", Some(&Value::String(title.into())), false)?;
        self.frontmatter.title = Some(title.to_string());
        self.title = title.to_string();
        Ok(())
    }

    pub fn set_created(&mut self, created: DateTime<Utc>) -> Result<()> {
        let text = created.to_rfc3339_opts(SecondsFormat::Secs, true);
        self.raw_frontmatter = set_yaml_key(&self.raw_frontmatter, "created", Some(&Value::String(text.clone())), false)?;
        self.frontmatter.created = Some(text);
        self.created = Some(created);
        Ok(())
    }

    pub fn set_aliases(&mut self, aliases: Vec<String>) -> Result<()> {
        let value = (!aliases.is_empty()).then(|| Value::Sequence(aliases.iter().cloned().map(Value::String).collect()));
        self.raw_frontmatter = set_yaml_key(&self.raw_frontmatter, "aliases", value.as_ref(), false)?;
        self.frontmatter.aliases = aliases;
        Ok(())
    }

    /// The whole file: frontmatter as written (plus any edits) and the
    /// untouched body.
    pub fn to_file_string(&self) -> String {
        let yaml = &self.raw_frontmatter;
        let newline = if yaml.is_empty() || yaml.ends_with('\n') { "" } else { "\n" };
        format!("---\n{yaml}{newline}---\n{}", self.body)
    }

    /// Atomically rewrite the file, keeping its permissions (see
    /// [`fsutil::write_atomic`](crate::fsutil::write_atomic)).
    pub fn save(&self) -> Result<()> {
        crate::fsutil::write_atomic(&self.path, self.to_file_string().as_bytes())
    }

    /// Render the body to sanitised HTML. `resolve` maps a wikilink slug to the
    /// target note's id; resolved links become `#/note/<id>`, the rest
    /// `#/missing/<slug>`. Raw HTML, event handlers and `javascript:` URLs in
    /// the note are stripped, since note files can come from anywhere.
    pub fn render_html(&self, resolve: impl Fn(&str) -> Option<String>) -> String {
        self.render(&resolve, None)
    }

    /// Like [`render_html`](Self::render_html); recipes are scaled to
    /// `servings` when given and possible.
    pub fn render(&self, resolve: &dyn Fn(&str) -> Option<String>, servings: Option<u32>) -> String {
        if self.kind == NoteKind::Recipe {
            let html = match (&self.recipe, &self.recipe_error) {
                (Some(recipe), _) => {
                    let scaled = servings.and_then(|n| crate::recipe::scaled(recipe, n));
                    crate::recipe::render_html(scaled.as_ref().unwrap_or(recipe), &self.title, resolve)
                }
                (None, error) => format!(
                    "<h1>{}</h1>\n<p>This recipe has a Cooklang error:</p>\n<pre>{}</pre>\n",
                    ammonia::clean_text(&self.title),
                    ammonia::clean_text(error.as_deref().unwrap_or("unknown error")),
                ),
            };
            return SANITIZER.clean(&html).to_string();
        }
        let events = Parser::new_ext(&self.body, MARKDOWN_OPTIONS).map(|event| match event {
            Event::Start(Tag::Link { link_type: link_type @ LinkType::WikiLink { .. }, dest_url, title, id }) => {
                let slug = slugify(dest_url.split('#').next().unwrap_or(""));
                let href = match resolve(&slug) {
                    Some(id) => format!("#/note/{id}"),
                    None => format!("#/missing/{slug}"),
                };
                Event::Start(Tag::Link { link_type, dest_url: CowStr::from(href), title, id })
            }
            e => e,
        });
        let mut html = String::new();
        pulldown_cmark::html::push_html(&mut html, events);
        SANITIZER.clean(&html).to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Note {
        Note::parse(Path::new("/n/my-note.md"), text, Utc::now()).unwrap()
    }

    #[test]
    fn frontmatter_and_inline_tags() {
        let n = parse("---\nid: 01ABC\ntags: [Rust, ideas]\ncolor: blue\n---\n# Big Idea\n\nSome #thinking about [[Other Note]] and [[x|alias]].\n\n```\n#notatag\n```\n");
        assert_eq!(n.id, "01ABC");
        assert_eq!(n.title, "Big Idea");
        assert_eq!(n.tags, vec!["rust", "ideas", "thinking"]);
        assert_eq!(n.links, vec!["other-note", "x"]);
        assert!(n.frontmatter.extra.contains_key("color"));
    }

    #[test]
    fn tags_as_string_and_no_frontmatter() {
        let n = parse("---\ntags: a, b\n---\nbody\n");
        assert_eq!(n.tags, vec!["a", "b"]);
        let n = parse("just text, heading-less");
        assert_eq!(n.title, "my-note");
        assert_eq!(n.id, "~my-note");
    }

    #[test]
    fn plain_text_spacing() {
        let n = parse("# T\n\nsee [[A Note]].\nnext\n\n- one\n- two\n");
        assert_eq!(n.plain_text, "T\nsee A Note. next\none\ntwo\n");
    }

    #[test]
    fn heading_is_not_a_tag() {
        let n = parse("# Title\n## Sub\n");
        assert!(n.tags.is_empty());
    }

    #[test]
    fn roundtrip_preserves_body() {
        let text = "---\nid: X\ncolor: blue\n---\n\n# T\n\nbody  \n";
        let n = parse(text);
        let out = n.to_file_string();
        assert!(out.ends_with("---\n\n# T\n\nbody  \n"));
        assert!(out.contains("color: blue"));
    }

    #[test]
    fn scalar_frontmatter_values() {
        let n = parse("---\ntitle: 1984\ntags: [2024, travel, true]\naliases: 7\n---\nbody\n");
        assert_eq!(n.title, "1984");
        assert_eq!(n.tags, vec!["2024", "travel", "true"]);
        assert_eq!(n.frontmatter.aliases, vec!["7"]);
        let n = parse("---\ntags: 2024\n---\n");
        assert_eq!(n.tags, vec!["2024"]);
    }

    #[test]
    fn created_dates_in_several_forms() {
        let at = |s: &str| parse_date(s).map(|d| d.to_rfc3339_opts(SecondsFormat::Secs, true));
        assert_eq!(at("2026-12-05T17:20:58Z").as_deref(), Some("2026-12-05T17:20:58Z"));
        assert_eq!(at("2026-12-05T09:20:58-08:00").as_deref(), Some("2026-12-05T17:20:58Z"));
        // No zone: local time, so a hand-written date stays that calendar day here.
        let local = |s: &str| parse_date(s).map(|d| d.with_timezone(&Local).naive_local().to_string());
        assert_eq!(local("2026-12-05 17:20:58").as_deref(), Some("2026-12-05 17:20:58"));
        assert_eq!(local("2026-12-05T17:20").as_deref(), Some("2026-12-05 17:20:00"));
        assert_eq!(local(" 2024-01-31 ").as_deref(), Some("2024-01-31 00:00:00"));
        for bad in ["", "yesterday", "2024-13-40", "31/01/2024"] {
            assert_eq!(at(bad), None, "{bad}");
        }
    }

    #[test]
    fn created_comes_from_frontmatter_and_can_be_set() {
        let n = parse("---\ncreated: 2024-01-31\n---\n# T\n");
        assert_eq!(n.created.unwrap().with_timezone(&Local).date_naive().to_string(), "2024-01-31");
        // Unreadable dates don't break the note.
        assert!(parse("---\ncreated: someday\n---\n# T\n").created.is_none());
        let mut n = parse("---\nid: X\n---\n# T\n");
        n.set_created(parse_date("2025-03-01T12:00:00Z").unwrap()).unwrap();
        assert_eq!(n.to_file_string(), "---\nid: X\ncreated: 2025-03-01T12:00:00Z\n---\n# T\n");
    }

    #[test]
    fn comma_list_items_are_separate_tags() {
        // What `memre new -t capital,economic,marx` used to write.
        let n = parse("---\ntags:\n- capital,economic,marx\n---\n# Capital\n");
        assert_eq!(n.tags, vec!["capital", "economic", "marx"]);
    }

    #[test]
    fn edits_keep_comments_order_and_formatting() {
        let text = "---\n# reading list\nzeta: 1\naliases:\n- a\n- b\nalpha:   'quoted'\n---\nbody\n";
        let mut n = parse(text);
        n.set_id("X1".into()).unwrap();
        n.set_aliases(vec!["a".into(), "b".into(), "c".into()]).unwrap();
        n.set_title("New").unwrap();
        assert_eq!(
            n.to_file_string(),
            "---\nid: X1\n# reading list\nzeta: 1\naliases:\n- a\n- b\n- c\nalpha:   'quoted'\ntitle: New\n---\nbody\n"
        );
        // Prefix of another key isn't mistaken for it.
        let mut n = parse("---\nidea: yes\n---\n");
        n.set_id("X2".into()).unwrap();
        assert_eq!(n.to_file_string(), "---\nid: X2\nidea: yes\n---\n");
        // No frontmatter at all.
        let mut n = parse("# T\n");
        n.set_id("X3".into()).unwrap();
        assert_eq!(n.to_file_string(), "---\nid: X3\n---\n# T\n");
        let reparsed = parse(&n.to_file_string());
        assert_eq!(reparsed.id, "X3");
        // Removing a key, and ambiguous strings stay strings.
        let mut n = parse("---\naliases:\n- a\nkeep: 1\n---\n");
        n.set_aliases(vec![]).unwrap();
        n.set_title("1984").unwrap();
        let out = n.to_file_string();
        assert!(out.starts_with("---\nkeep: 1\ntitle: '1984'\n---"), "{out}");
    }

    #[test]
    fn inline_tags_need_a_real_boundary() {
        let n = parse("use \\#escaped and **b**#glued and &amp;#entity and x#mid but #real (#paren)\n\n#start of block");
        assert_eq!(n.tags, vec!["real", "paren", "start"]);
    }

    #[test]
    fn hex_colours_are_not_tags() {
        let n = parse("colours #fff #c0ffee #a1b2c3ff and #eee but #add #cafe #bad are tags");
        assert_eq!(n.tags, vec!["add", "cafe", "bad"]);
    }

    #[test]
    fn rendering_strips_scripts() {
        let n = parse("hi <img src=x onerror=\"alert(1)\"> <script>alert(2)</script> [x](javascript:alert(3)) <a href=\"https://ok.example\">ok</a>\n\n- [x] done\n\n<input type=\"text\" value=\"no\">\n");
        let html = n.render_html(|_| None);
        for bad in ["onerror", "<script", "alert(2)", "javascript:", "type=\"text\""] {
            assert!(!html.contains(bad), "{bad} in {html}");
        }
        assert!(html.contains("<img src=\"x\">"), "{html}");
        assert!(html.contains("href=\"https://ok.example\""), "{html}");
        assert!(html.contains("type=\"checkbox\""), "{html}");
    }

    #[test]
    fn recipes_are_notes() {
        let text = "---\nid: R1\ntags: [dinner]\nservings: 2\n---\nCook @rice{1%cup} in a #pot{} with @@stock{250%ml}.\n";
        let n = Note::parse(Path::new("/n/Rice Pilaf.cook"), text, Utc::now()).unwrap();
        assert_eq!(n.kind, NoteKind::Recipe);
        assert_eq!(n.id, "R1");
        assert_eq!(n.title, "Rice Pilaf");
        assert_eq!(n.tags, vec!["dinner", "recipe"]);
        assert_eq!(n.links, vec!["stock"]);
        assert!(n.plain_text.contains("rice"), "{}", n.plain_text);
        let html = n.render(&|_| None, Some(4));
        // Scaled 2 → 4 servings (the crate also normalises units: cup → c).
        assert!(html.contains("<span class=\"qty\">2 c</span> rice"), "{html}");
        assert!(html.contains("<span class=\"qty\">500 ml</span> stock"), "{html}");
        assert!(html.contains("class=\"ingredient\""), "{html}");
        // Editing frontmatter works the same as for markdown.
        let mut n = n;
        n.set_title("Pilaf").unwrap();
        assert!(n.to_file_string().contains("title: Pilaf\n---\nCook @rice"));
    }

    #[test]
    fn broken_recipe_still_loads() {
        let n = Note::parse(Path::new("/n/bad.cook"), "Add @salt{1%tsp", Utc::now()).unwrap();
        assert_eq!(n.kind, NoteKind::Recipe);
        let html = n.render_html(|_| None);
        assert!(html.contains("<h1>bad</h1>"), "{html}");
    }

    #[test]
    fn renders_wikilinks() {
        let n = parse("see [[Other Note]] and [[nope]]");
        let html = n.render_html(|s| (s == "other-note").then(|| "ID1".to_string()));
        assert!(html.contains("href=\"#/note/ID1\""), "{html}");
        assert!(html.contains("href=\"#/missing/nope\""), "{html}");
    }
}
