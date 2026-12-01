use crate::slug::{normalize_tag, slugify};
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use pulldown_cmark::{CowStr, Event, LinkType, Options, Parser, Tag, TagEnd};
use regex::Regex;
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

/// YAML frontmatter. Keys memre doesn't know about are kept in `extra` and
/// written back unchanged.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Frontmatter {
    /// Stable identity: survives renames, used in URLs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, deserialize_with = "string_or_list", skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Previous slugs. `[[old-slug]]` still resolves to this note.
    #[serde(default, deserialize_with = "string_or_list", skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml_ng::Value>,
}

/// Accept `tags: [a, b]`, `tags: a, b` or `tags: a`.
fn string_or_list<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMany {
        One(String),
        Many(Vec<String>),
        Null(()),
    }
    Ok(match OneOrMany::deserialize(d)? {
        OneOrMany::One(s) => s.split(',').map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect(),
        OneOrMany::Many(v) => v,
        OneOrMany::Null(()) => vec![],
    })
}

/// A parsed note file.
#[derive(Debug, Clone)]
pub struct Note {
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
    /// Markdown after the frontmatter, byte-for-byte.
    pub body: String,
    /// Body text with markup stripped, for indexing.
    pub plain_text: String,
    pub modified: DateTime<Utc>,
}

pub const MARKDOWN_OPTIONS: Options = Options::ENABLE_TABLES
    .union(Options::ENABLE_STRIKETHROUGH)
    .union(Options::ENABLE_TASKLISTS)
    .union(Options::ENABLE_FOOTNOTES)
    .union(Options::ENABLE_WIKILINKS);

static INLINE_TAG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:^|[\s(])#([A-Za-z][\w/-]*)").unwrap());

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

impl Note {
    pub fn load(path: &Path) -> Result<Note> {
        let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        let modified = std::fs::metadata(path)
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

        let mut tags: Vec<String> = Vec::new();
        let mut push_tag = |t: &str| {
            let t = normalize_tag(t);
            if !t.is_empty() && !tags.contains(&t) {
                tags.push(t);
            }
        };
        frontmatter.tags.iter().for_each(|t| push_tag(t));

        let mut links = Vec::new();
        let mut plain_text = String::new();
        let mut first_h1: Option<String> = None;
        let mut in_h1 = false;
        let mut in_code_block = false;
        for event in Parser::new_ext(body, MARKDOWN_OPTIONS) {
            match event {
                Event::Start(Tag::Heading { level: pulldown_cmark::HeadingLevel::H1, .. })
                    if first_h1.is_none() =>
                {
                    in_h1 = true;
                    first_h1 = Some(String::new());
                }
                Event::Start(Tag::CodeBlock(_)) => in_code_block = true,
                Event::End(TagEnd::CodeBlock) => {
                    in_code_block = false;
                    plain_text.push('\n');
                }
                Event::Start(Tag::Link { link_type: LinkType::WikiLink { .. }, dest_url, .. }) => {
                    let target = slugify(dest_url.split('#').next().unwrap_or(""));
                    if !links.contains(&target) {
                        links.push(target);
                    }
                }
                Event::Text(ref t) | Event::Code(ref t) => {
                    if in_h1 {
                        first_h1.as_mut().unwrap().push_str(t);
                    }
                    if !in_code_block && matches!(event, Event::Text(_)) {
                        for cap in INLINE_TAG.captures_iter(t) {
                            push_tag(&cap[1]);
                        }
                    }
                    plain_text.push_str(t);
                }
                Event::SoftBreak | Event::HardBreak => plain_text.push(' '),
                // Separate blocks so words from adjacent blocks don't run together.
                Event::End(
                    TagEnd::Paragraph
                    | TagEnd::Heading(_)
                    | TagEnd::Item
                    | TagEnd::TableCell
                    | TagEnd::BlockQuote(_),
                ) => {
                    in_h1 = false;
                    plain_text.push('\n');
                }
                _ => {}
            }
        }

        let title = frontmatter
            .title
            .clone()
            .or(first_h1.filter(|h| !h.trim().is_empty()))
            .unwrap_or_else(|| slug.clone());

        Ok(Note {
            id: frontmatter.id.clone().unwrap_or_else(|| format!("~{slug}")),
            slug,
            path: path.to_path_buf(),
            title,
            tags,
            links,
            frontmatter,
            body: body.to_string(),
            plain_text,
            modified,
        })
    }

    pub fn has_stable_id(&self) -> bool {
        self.frontmatter.id.is_some()
    }

    /// The whole file: frontmatter followed by the untouched body.
    pub fn to_file_string(&self) -> Result<String> {
        let yaml = serde_yaml_ng::to_string(&self.frontmatter)?;
        Ok(format!("---\n{yaml}---\n{}", self.body))
    }

    pub fn save(&self) -> Result<()> {
        let tmp = self.path.with_extension("md.memre-tmp");
        std::fs::write(&tmp, self.to_file_string()?)?;
        std::fs::rename(&tmp, &self.path)?;
        Ok(())
    }

    /// Render the body to HTML. `resolve` maps a wikilink slug to the target
    /// note's id; resolved links become `#/note/<id>`, the rest `#/missing/<slug>`.
    pub fn render_html(&self, resolve: impl Fn(&str) -> Option<String>) -> String {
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
        html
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
        let out = n.to_file_string().unwrap();
        assert!(out.ends_with("---\n\n# T\n\nbody  \n"));
        assert!(out.contains("color: blue"));
    }

    #[test]
    fn renders_wikilinks() {
        let n = parse("see [[Other Note]] and [[nope]]");
        let html = n.render_html(|s| (s == "other-note").then(|| "ID1".to_string()));
        assert!(html.contains("href=\"#/note/ID1\""), "{html}");
        assert!(html.contains("href=\"#/missing/nope\""), "{html}");
    }
}
