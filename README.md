# memre

remember what you've been doing

Markdown notes written in your `$EDITOR`, organised with tags and `[[links]]`,
searchable from the terminal or a local web UI.

## Notes

Notes are plain `*.md` files in a single directory (`~/notes` by default). The
files are the source of truth; memre's index is rebuilt from them on start.

```markdown
---
id: 01M8QVD8WSFN77N35K2KQ8GPRY   # stable identity, added by memre
tags: [rust, ideas]
aliases: [old-slug]              # previous names; [[old-slug]] still resolves
created: 2026-12-01T03:47:08Z
---

# Graph of notes

Inline #tags work too. Link with [[Other Note]], [[other-note|custom text]]
or [[other-note#heading]].
```

- **Filename** is the slug of the title (`Graph of notes` → `graph-of-notes.md`).
- **Title** is frontmatter `title`, else the first `# heading`, else the slug.
- **Tags** come from frontmatter and inline `#tags` (not headings or code).
- **Renaming**: `memre mv <note> <new title>` renames the file, records the old
  slug in `aliases`, and rewrites `[[links]]` in other notes. Each note's `id`
  never changes, so the web UI's URLs survive renames.
- Unknown frontmatter keys are preserved.
- **Dates**: a note's *created* date is its frontmatter `created:` (a timestamp,
  or a plain date like `2024-01-31` in local time). memre writes one when it
  gives a note its `id`, using the file's oldest timestamp. *Updated* is the
  file's modification time; memre's own housekeeping (adding an `id`) doesn't
  change it.

## Recipes

`.cook` files in the notes folder are [Cooklang](https://cooklang.org) recipes,
parsed with the official [`cooklang`](https://crates.io/crates/cooklang) crate.
They're notes like any other: frontmatter `id`/`title`/`tags` (plus an automatic
`#recipe` tag), searchable, and part of the graph.

```cooklang
---
title: Chili con carne
tags: [dinner, spicy]
servings: 4
prep time: 15 min
cook time: 1 hour
---

Brown @ground beef{500%g} with @onion{1}(diced) in a #dutch oven{}.

Simmer for ~{1%hour}. Serve with @@cornbread{1%batch}.
```

- The page shows ingredients (repeat mentions merged), cookware and numbered
  steps, and a servings control that scales quantities when `servings` is a number.
- `@@other recipe{}` references link to that recipe (Links to / Linked from).
- `[[Chili con carne]]` in a markdown note links to the recipe.
- A recipe with a syntax error still loads and shows the parser's message.
- `memre new --recipe Chili con carne -t dinner` starts one from a template.

## The graph

Every note is a node; edges connect similar notes. An edge's score (0–1) blends

- **text** — TF-IDF cosine similarity (the title counts double),
- **tags** — overlap weighted so that sharing a rare tag counts for more than
  sharing a common one (ignored when neither note has tags),
- **links** — a bonus when either note `[[links]]` to the other.

Each note keeps its strongest 8 edges scoring at least 0.10, plus all explicit
links. Tags count for more the rarer they are, so in a small folder a shared
tag weighs less; an explicit `[[link]]` always connects two notes. Each note page lists its similar notes and why; the Graph view shows the
whole thing (filtered by the selected tags), and `memre similar <note>` prints
the score breakdown in the terminal.

## Usage

```sh
memre new Graph of notes -t rust -t ideas   # create and open in $EDITOR
memre new -r Pumpkin pie -t baking          # a Cooklang recipe (.cook)
memre edit graph                            # by slug, alias, id or best search hit
memre ls -t ideas
memre search tf-idf
memre tags
memre similar sourdough                     # neighbours with score breakdown
memre mv graph-of-notes "Note graph"
memre serve                                 # http://127.0.0.1:7878
```

Config lives in `~/.config/memre/config.toml`:

```toml
notes_dir = "~/notes"
port = 7878
```

`MEMRE_DIR` or `--dir` override `notes_dir`.

The graph can be tuned too; every key is optional:

```toml
[similarity]
min_score = 0.10      # drop connections scoring below this (0..1); links always stay
max_neighbors = 8     # each note keeps at most this many of its strongest connections
text_weight = 0.6     # how much shared wording counts (0..1)
tag_weight = 0.4      # how much shared tags count (0..1)
link_bonus = 0.3      # added when either note [[links]] to the other (0..1)
```

`memre similar <note>` shows each connection's score, which helps when
choosing a cutoff.

## Development

```
crates/memre-core   parsing, index (tantivy), similarity graph, vault, rename
crates/memre        CLI + dropshot HTTP server + file watcher
web/                Lit + @mk/film UI, built with Vite
  src/memre-app.ts    shell: top bar, routing, shared tag list, live refresh
  src/pages/          one component per page; each loads its own data
  src/components/     note table, tag filter
  src/memre-graph.ts  the graph (d3-force on canvas)
```

```sh
cargo nextest run                   # Rust tests
(cd web && npm test)                # web tests (node --test)
(cd web && npm install && npm run build)
cargo run -- serve                  # serves web/dist (embedded in release builds)

# frontend with hot reload, proxying /api to a running `memre serve`:
(cd web && npm run dev)
```

`memre openapi` prints the API's OpenAPI document.
