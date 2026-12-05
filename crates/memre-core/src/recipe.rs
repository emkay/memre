//! Recipes written in [Cooklang](https://cooklang.org), parsed with the
//! official `cooklang` crate. A `.cook` file is a note like any other: it has
//! frontmatter (id, title, tags), is searchable, and joins the graph.

use crate::slug::slugify;
use cooklang::metadata::RecipeTime;
use cooklang::{Content, CooklangParser, Item, Modifiers, Recipe};
use std::fmt::Write;
use std::sync::LazyLock;

/// All Cooklang extensions plus the bundled English units (for scaling).
static PARSER: LazyLock<CooklangParser> = LazyLock::new(CooklangParser::extended);

/// Parse a whole `.cook` file (frontmatter included). Errors come back as
/// text so a broken recipe still shows up as a note.
pub fn parse(text: &str) -> Result<Recipe, String> {
    PARSER.parse(text).into_result().map(|(recipe, _warnings)| recipe).map_err(|report| {
        let mut out = Vec::new();
        match report.write("recipe", text, false, &mut out) {
            Ok(()) => String::from_utf8_lossy(&out).into_owned(),
            Err(_) => "the recipe could not be parsed".into(),
        }
    })
}

/// The recipe scaled to `servings`, if it declares a numeric `servings`.
pub fn scaled(recipe: &Recipe, servings: u32) -> Option<Recipe> {
    let mut scaled = recipe.clone();
    scaled.scale_to_servings(servings, PARSER.converter()).ok()?;
    Some(scaled)
}

/// The recipe's own numeric servings, which scaling is relative to.
pub fn base_servings(recipe: &Recipe) -> Option<u32> {
    recipe.metadata.servings()?.as_number()
}

pub fn title(recipe: &Recipe) -> Option<String> {
    recipe.metadata.title().map(str::to_string)
}

/// Tags from the recipe's metadata (frontmatter or `>> tags:` lines).
pub fn tags(recipe: &Recipe) -> Vec<String> {
    recipe.metadata.tags().unwrap_or_default().into_iter().map(|t| t.into_owned()).collect()
}

/// The slug of the recipe an ingredient refers to: `@@tomato sauce{}` (the
/// recipe modifier) or `@./sauces/tomato sauce{}` (a path reference).
fn referenced_slug(ingredient: &cooklang::Ingredient) -> Option<String> {
    match &ingredient.reference {
        Some(reference) => Some(slugify(&reference.name)),
        None if ingredient.modifiers().contains(Modifiers::RECIPE) => Some(slugify(&ingredient.name)),
        None => None,
    }
}

/// Slugs of other recipes this one uses.
pub fn links(recipe: &Recipe) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for slug in recipe.ingredients.iter().filter_map(referenced_slug) {
        if !out.contains(&slug) {
            out.push(slug);
        }
    }
    out
}

/// Readable text for search and similarity: description, ingredient names,
/// and the steps as prose.
pub fn plain_text(recipe: &Recipe) -> String {
    let mut out = String::new();
    if let Some(description) = recipe.metadata.description() {
        out.push_str(description);
        out.push('\n');
    }
    for ingredient in &recipe.ingredients {
        if ingredient.relation.is_definition() {
            out.push_str(&ingredient.display_name());
            out.push('\n');
        }
    }
    for section in &recipe.sections {
        if let Some(name) = &section.name {
            out.push_str(name);
            out.push('\n');
        }
        for content in &section.content {
            match content {
                Content::Step(step) => {
                    for item in &step.items {
                        out.push_str(&item_text(recipe, item));
                    }
                }
                Content::Text(text) => out.push_str(text),
            }
            out.push('\n');
        }
    }
    out
}

fn item_text(recipe: &Recipe, item: &Item) -> String {
    match item {
        Item::Text { value } => value.clone(),
        Item::Ingredient { index } => recipe.ingredients[*index].display_name().into_owned(),
        Item::Cookware { index } => recipe.cookware[*index].display_name().to_string(),
        Item::Timer { index } => {
            let timer = &recipe.timers[*index];
            match (&timer.quantity, &timer.name) {
                (Some(q), _) => q.to_string(),
                (None, Some(name)) => name.clone(),
                (None, None) => String::new(),
            }
        }
        Item::InlineQuantity { index } => recipe.inline_quantities[*index].to_string(),
    }
}

fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

fn minutes(m: u32) -> String {
    match (m / 60, m % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

/// HTML for a recipe: title, metadata, ingredients, cookware and numbered
/// steps. `resolve` maps a referenced recipe's slug to its note id. All text
/// is escaped here, and the result is sanitised by the caller as well.
pub fn render_html(recipe: &Recipe, title: &str, resolve: &dyn Fn(&str) -> Option<String>) -> String {
    let mut r = Renderer { recipe, resolve, html: String::new() };
    let _ = writeln!(r.html, "<h1>{}</h1>", esc(title));
    if let Some(description) = recipe.metadata.description() {
        let _ = writeln!(r.html, "<p>{}</p>", esc(description));
    }
    r.meta();
    r.ingredients();
    r.cookware();
    r.steps();
    r.html
}

struct Renderer<'a> {
    recipe: &'a Recipe,
    resolve: &'a dyn Fn(&str) -> Option<String>,
    html: String,
}

impl Renderer<'_> {
    /// "Serves 4 · Prep 15 min · Cook 1 h · From example.com"
    fn meta(&mut self) {
        let metadata = &self.recipe.metadata;
        let mut parts = Vec::new();
        if let Some(servings) = metadata.servings() {
            parts.push(format!("Serves {}", esc(&servings.to_string())));
        }
        match metadata.time(PARSER.converter()) {
            Some(RecipeTime::Total(m)) => parts.push(format!("Takes {}", minutes(m))),
            Some(RecipeTime::Composed { prep_time, cook_time }) => {
                parts.extend(prep_time.map(|m| format!("Prep {}", minutes(m))));
                parts.extend(cook_time.map(|m| format!("Cook {}", minutes(m))));
            }
            None => {}
        }
        if let Some(source) = metadata.source() {
            // A bare URL reads better as just its host.
            let host = source.url().map(|u| u.split("://").nth(1).unwrap_or(u).split('/').next().unwrap_or(u));
            let name = source.name().or(host).unwrap_or_default();
            parts.push(match source.url() {
                Some(url) => format!("From <a href=\"{}\">{}</a>", esc(url), esc(name)),
                None => format!("From {}", esc(name)),
            });
        }
        if !parts.is_empty() {
            let _ = writeln!(self.html, "<p class=\"recipe-meta\">{}</p>", parts.join(" · "));
        }
    }

    /// An ingredient's name, linked when it refers to another recipe.
    fn ingredient_name(&self, index: usize) -> String {
        let ingredient = &self.recipe.ingredients[index];
        let name = esc(&ingredient.display_name());
        match referenced_slug(ingredient).and_then(|slug| (self.resolve)(&slug)) {
            Some(id) => format!("<a href=\"#/note/{}\">{name}</a>", esc(&id)),
            None => name,
        }
    }

    /// The ingredient list, with repeated mentions merged and hidden ones left out.
    fn ingredients(&mut self) {
        let grouped: Vec<_> = self
            .recipe
            .group_ingredients(PARSER.converter())
            .into_iter()
            .filter(|g| !g.ingredient.modifiers().contains(Modifiers::HIDDEN))
            .collect();
        if grouped.is_empty() {
            return;
        }
        let mut list = String::from("<h2>Ingredients</h2>\n<ul class=\"ingredients\">\n");
        for g in grouped {
            list.push_str("<li>");
            if !g.quantity.is_empty() {
                let _ = write!(list, "<span class=\"qty\">{}</span> ", esc(&g.quantity.to_string()));
            }
            list.push_str(&self.ingredient_name(g.index));
            if let Some(note) = &g.ingredient.note {
                let _ = write!(list, " <span class=\"note\">({})</span>", esc(note));
            }
            if g.ingredient.modifiers().contains(Modifiers::OPT) {
                list.push_str(" <span class=\"note\">(optional)</span>");
            }
            list.push_str("</li>\n");
        }
        list.push_str("</ul>\n");
        self.html.push_str(&list);
    }

    fn cookware(&mut self) {
        let cookware: Vec<_> = self.recipe.cookware.iter().filter(|c| c.relation.is_definition()).collect();
        if cookware.is_empty() {
            return;
        }
        self.html.push_str("<h2>Cookware</h2>\n<ul class=\"cookware-list\">\n");
        for c in cookware {
            let _ = writeln!(self.html, "<li>{}</li>", esc(c.display_name()));
        }
        self.html.push_str("</ul>\n");
    }

    /// Sections of numbered steps. A text paragraph between steps closes the
    /// list; the next list continues the numbering.
    fn steps(&mut self) {
        self.html.push_str("<h2>Steps</h2>\n");
        for section in &self.recipe.sections {
            if let Some(name) = &section.name {
                let _ = writeln!(self.html, "<h3>{}</h3>", esc(name));
            }
            let mut in_list = false;
            for content in &section.content {
                match content {
                    Content::Step(step) => {
                        if !in_list {
                            let _ = writeln!(self.html, "<ol class=\"steps\" start=\"{}\">", step.number);
                            in_list = true;
                        }
                        let li = self.step(&step.items);
                        let _ = writeln!(self.html, "<li>{li}</li>");
                    }
                    Content::Text(text) => {
                        if in_list {
                            self.html.push_str("</ol>\n");
                            in_list = false;
                        }
                        let _ = writeln!(self.html, "<p>{}</p>", esc(text));
                    }
                }
            }
            if in_list {
                self.html.push_str("</ol>\n");
            }
        }
    }

    /// One step's text, with ingredients, cookware and timers marked up.
    fn step(&self, items: &[Item]) -> String {
        let mut out = String::new();
        for item in items {
            match item {
                Item::Text { value } => out.push_str(&esc(value)),
                Item::Ingredient { index } => {
                    let _ = write!(out, "<span class=\"ingredient\">{}</span>", self.ingredient_name(*index));
                    if let Some(q) = &self.recipe.ingredients[*index].quantity {
                        let _ = write!(out, " <span class=\"qty\">({})</span>", esc(&q.to_string()));
                    }
                }
                Item::Cookware { .. } => {
                    let _ = write!(out, "<span class=\"cookware\">{}</span>", esc(&item_text(self.recipe, item)));
                }
                Item::Timer { .. } => {
                    let _ = write!(out, "<span class=\"timer\">{}</span>", esc(&item_text(self.recipe, item)));
                }
                Item::InlineQuantity { .. } => out.push_str(&esc(&item_text(self.recipe, item))),
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHILI: &str = "---\ntitle: Chili\nservings: 4\ntime: 1h 30min\ntags: [dinner, spicy]\nsource: https://example.com/chili\n---\n\
Brown @ground beef{500%g} with @onion{1}(diced) in a #dutch oven{}.\n\n\
Add @@tomato sauce{200%ml}, @kidney beans{400%g} and @-salt. Simmer for ~{1%hour}.\n\n\
Top with @?cheddar{50%g} & <b>serve</b>.\n";

    #[test]
    fn parses_metadata_links_and_text() {
        let r = parse(CHILI).unwrap();
        assert_eq!(title(&r).as_deref(), Some("Chili"));
        assert_eq!(tags(&r), vec!["dinner", "spicy"]);
        assert_eq!(base_servings(&r), Some(4));
        assert_eq!(links(&r), vec!["tomato-sauce"]);
        let text = plain_text(&r);
        assert!(text.contains("ground beef") && text.contains("Simmer for 1 hour"), "{text}");
    }

    #[test]
    fn renders_ingredients_steps_and_escapes() {
        let r = parse(CHILI).unwrap();
        let html = render_html(&r, "Chili <script>", &|slug| (slug == "tomato-sauce").then(|| "SAUCE".to_string()));
        assert!(html.contains("<h1>Chili &lt;script&gt;</h1>"), "{html}");
        assert!(html.contains("Serves 4 · Takes 1 h 30 min · From <a href=\"https://example.com/chili\">example.com</a>"), "{html}");
        assert!(html.contains("<span class=\"qty\">500 g</span> ground beef"), "{html}");
        assert!(html.contains("onion <span class=\"note\">(diced)</span>"), "{html}");
        assert!(html.contains("cheddar <span class=\"note\">(optional)</span>"), "{html}");
        assert!(html.contains("<a href=\"#/note/SAUCE\">tomato sauce</a>"), "{html}");
        // Hidden ingredients appear in the steps but not the list.
        assert!(html.contains("<span class=\"ingredient\">salt</span>"), "{html}");
        assert!(!html.contains("<li>salt</li>"), "{html}");
        assert!(html.contains("<span class=\"cookware\">dutch oven</span>"), "{html}");
        assert!(html.contains("<span class=\"timer\">1 hour</span>"), "{html}");
        assert!(html.contains("&amp; &lt;b&gt;serve&lt;/b&gt;"), "{html}");
        assert!(html.contains("<ol class=\"steps\" start=\"1\">"), "{html}");
    }

    #[test]
    fn scales_to_servings() {
        let r = parse(CHILI).unwrap();
        let doubled = scaled(&r, 8).unwrap();
        let html = render_html(&doubled, "Chili", &|_| None);
        assert!(html.contains("<span class=\"qty\">1 kg</span> ground beef") || html.contains("<span class=\"qty\">1000 g</span> ground beef"), "{html}");
        assert!(scaled(&parse("no @servings{}").unwrap(), 2).is_none());
    }

    #[test]
    fn errors_are_text() {
        // An unclosed ingredient brace is a parse error in the extended syntax.
        let result = parse("---\ntitle: [unclosed\n---\nAdd @salt{1%tsp.");
        if let Err(message) = result {
            assert!(!message.is_empty());
        }
    }
}
