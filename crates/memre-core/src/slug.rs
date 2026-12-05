/// Turn a title into a filename-safe slug: ASCII, lowercase, words joined by `-`.
pub fn slugify(title: &str) -> String {
    let ascii = deunicode::deunicode(title).to_lowercase();
    let mut out = String::with_capacity(ascii.len());
    for c in ascii.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() { "untitled".into() } else { out }
}

/// Split comma-separated tag lists (`"a, b,c"`) into separate entries. A tag
/// can't contain a comma: filters (`?tags=a,b`) use it as the separator.
pub fn split_tag_list<'a>(items: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    items.into_iter().flat_map(|s| s.split(',')).map(str::trim).filter(|t| !t.is_empty()).map(String::from).collect()
}

/// Normalise a tag: lowercase, trimmed, no leading `#`.
pub fn normalize_tag(tag: &str) -> String {
    tag.trim().trim_start_matches('#').to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs() {
        assert_eq!(slugify("Hello, World!"), "hello-world");
        assert_eq!(slugify("  Café   notes  "), "cafe-notes");
        assert_eq!(slugify("???"), "untitled");
        assert_eq!(slugify("Rust 2024: edition"), "rust-2024-edition");
    }

    #[test]
    fn tag_lists_split_on_commas() {
        assert_eq!(split_tag_list(["capital,economic,marx"]), vec!["capital", "economic", "marx"]);
        assert_eq!(split_tag_list(["a, b", " c ", "", ","]), vec!["a", "b", "c"]);
    }
}
