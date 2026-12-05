import { LitElement, css, html, nothing, type TemplateResult } from 'lit'
import { unsafeHTML } from 'lit/directives/unsafe-html.js'
import './memre-graph.ts'
import {
  NotFound,
  SEARCH_LIMIT,
  getGraph,
  getNote,
  listNotes,
  listTags,
  subscribe,
  type GraphView,
  type ListedNote,
  type NoteDetail,
  type NoteSummary,
  type Similar,
  type TagCount,
} from './api.ts'
import { dataKey, href, parseRoute, section, type Route } from './routes.ts'
import { editCommand, newCommand } from './shell.ts'
import type { TableColumn, TableRow } from '@mk/film/data/table'

const score = (n: number) => n.toFixed(2)

/** Plain-language reason two notes are connected. */
function why (c: { text: number; linked: boolean; shared_tags: string[] }): string {
  const parts: string[] = []
  if (c.linked) parts.push('linked')
  if (c.shared_tags.length) parts.push(c.shared_tags.map(t => `#${t}`).join(' '))
  if (c.text >= 0.1) parts.push(`similar text (${score(c.text)})`)
  return parts.join(' · ')
}

const dateFmt = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' })
const relFmt = new Intl.RelativeTimeFormat(undefined, { numeric: 'auto' })
const UNITS: [Intl.RelativeTimeFormatUnit, number][] = [
  ['year', 365 * 86400],
  ['month', 30 * 86400],
  ['week', 7 * 86400],
  ['day', 86400],
  ['hour', 3600],
  ['minute', 60],
]

/** "3 days ago", "last week", "now". */
function ago (iso: string): string {
  const secs = (new Date(iso).getTime() - Date.now()) / 1000
  for (const [unit, size] of UNITS) {
    if (Math.abs(secs) >= size) return relFmt.format(Math.round(secs / size), unit)
  }
  return relFmt.format(0, 'second')
}

/** A tag that links to its page. */
const tagLink = (tag: string) => html`<a class="tag-link" href=${href.tag(tag)}><film-tag>#${tag}</film-tag></a>`

export class MemreApp extends LitElement {
  static properties = {
    route: { state: true },
    notes: { state: true },
    tags: { state: true },
    detail: { state: true },
    graph: { state: true },
    error: { state: true },
    narrow: { state: true },
    servings: { state: true },
  }

  declare route: Route
  /** Notes for the notes index or the current tag page. */
  declare notes: ListedNote[] | null
  declare tags: TagCount[]
  declare detail: NoteDetail | null | 'not-found'
  declare graph: GraphView | null
  declare error: string
  /** Phone-sized viewport: lists instead of tables. */
  declare narrow: boolean
  /** Servings the open recipe is scaled to; null for as written. */
  declare servings: number | null

  private unsubscribe?: () => void
  private searchTimer?: number
  private abort?: AbortController
  private narrowQuery = window.matchMedia('(max-width: 48rem)')

  constructor () {
    super()
    this.route = parseRoute(location.hash)
    this.notes = null
    this.tags = []
    this.detail = null
    this.graph = null
    this.error = ''
    this.narrow = this.narrowQuery.matches
    this.servings = null
  }

  connectedCallback () {
    super.connectedCallback()
    window.addEventListener('hashchange', this.onHashChange)
    window.addEventListener('keydown', this.onKeyDown)
    this.narrowQuery.addEventListener('change', this.onNarrowChange)
    this.unsubscribe = subscribe(() => this.load())
    this.load()
  }

  disconnectedCallback () {
    super.disconnectedCallback()
    window.removeEventListener('hashchange', this.onHashChange)
    window.removeEventListener('keydown', this.onKeyDown)
    this.narrowQuery.removeEventListener('change', this.onNarrowChange)
    this.unsubscribe?.()
  }

  // ---- routing & data -----------------------------------------------------

  private onHashChange = () => {
    const prev = this.route
    this.route = parseRoute(location.hash)
    // A different subject: drop the old data (and recipe scaling) so it never
    // shows under the new heading.
    if (dataKey(prev) !== dataKey(this.route)) {
      this.notes = null
      this.detail = null
      this.servings = null
      window.scrollTo(0, 0)
    }
    this.load()
  }

  /** Go to `target`; `replace` avoids a history entry per keystroke. */
  private navigate (target: string, replace = false) {
    if (replace) {
      history.replaceState(null, '', target)
      this.onHashChange()
    } else {
      location.hash = target
    }
  }

  private onNarrowChange = () => {
    this.narrow = this.narrowQuery.matches
  }

  /** `/` focuses search, like most tools. */
  private onKeyDown = (e: KeyboardEvent) => {
    if (e.key !== '/' || e.ctrlKey || e.metaKey || e.altKey) return
    const target = e.composedPath()[0] as HTMLElement | undefined
    if (target?.closest?.('input, textarea, [contenteditable]')) return
    e.preventDefault()
    this.renderRoot.querySelector<HTMLElement>('film-search')?.focus()
  }

  private fail = (e: unknown) => {
    if (e instanceof DOMException && e.name === 'AbortError') return
    this.error = e instanceof Error ? e.message : String(e)
  }

  /** Fetch what the current route needs (and the tag list, used everywhere). */
  private load () {
    this.abort?.abort()
    const abort = (this.abort = new AbortController())
    const { signal } = abort
    // Each load starts clean; any failure below sets it again.
    this.error = ''
    listTags().then(t => (this.tags = t), this.fail)
    const r = this.route
    switch (r.kind) {
      case 'notes':
        listNotes(r.q, r.tags, signal).then(n => (this.notes = n), this.fail)
        break
      case 'tag':
        listNotes('', [r.tag], signal).then(n => (this.notes = n), this.fail)
        break
      case 'note':
        getNote(r.key, signal, this.servings ?? undefined).then(
          d => (this.detail = d),
          e => (e instanceof NotFound ? (this.detail = 'not-found') : this.fail(e)),
        )
        break
      case 'graph':
        getGraph(r.tags, signal).then(g => (this.graph = g), this.fail)
        break
    }
  }

  private onSearchInput (e: Event) {
    const q = (e.target as HTMLInputElement).value ?? ''
    clearTimeout(this.searchTimer)
    this.searchTimer = window.setTimeout(() => {
      const tags = this.route.kind === 'notes' ? this.route.tags : []
      // Typing from another page opens the index; refining a search replaces it.
      this.navigate(href.notes(q, tags), this.route.kind === 'notes')
    }, 150)
  }

  // ---- layout -------------------------------------------------------------

  render () {
    const current = section(this.route)
    const q = this.route.kind === 'notes' ? this.route.q : ''
    const navLink = (name: typeof current, target: string, label: string) =>
      html`<film-link href=${target} aria-current=${current === name ? 'page' : 'false'}>${label}</film-link>`
    return html`
      <header class="topbar">
        <film-cluster space="s0" align="center" justify="space-between">
          <film-cluster space="s1" align="center" class="topbar-start">
            <a class="brand" href=${href.notes()}>memre</a>
            <film-search
              class="search"
              aria-label="Search notes"
              placeholder="Search…  ( / )"
              .value=${q}
              @input=${this.onSearchInput}
              @film-search=${this.onSearchInput}
            ></film-search>
          </film-cluster>
          <nav aria-label="Sections">
            <film-cluster space="s1">
              ${navLink('notes', href.notes(), 'Notes')} ${navLink('tags', href.tags(), 'Tags')}
              ${navLink('graph', href.graph(), 'Graph')}
            </film-cluster>
          </nav>
        </film-cluster>
      </header>
      <main>
        ${this.error ? html`<film-alert variant="danger">${this.error}</film-alert>` : nothing} ${this.renderPage()}
      </main>
    `
  }

  private renderPage () {
    const r = this.route
    switch (r.kind) {
      case 'notes':
        return this.renderNotesIndex(r.q, r.tags)
      case 'tags':
        return this.renderTagsIndex()
      case 'tag':
        return this.renderTagPage(r.tag)
      case 'note':
        return this.renderNotePage()
      case 'missing': {
        // The slug comes from the URL, so the command is quoted like any other.
        const cmd = newCommand(r.slug)
        return html`
          <film-alert variant="warning">
            There's no note called <code>${r.slug}</code> yet.${cmd ? html` Create it with <code>${cmd}</code>.` : nothing}
          </film-alert>
        `
      }
      case 'graph':
        return this.renderGraph(r.focus, r.tags)
    }
  }

  /** Page heading with optional aside (counts, actions). */
  private pageHeader (title: unknown, aside: unknown = nothing, crumbs: TemplateResult | typeof nothing = nothing) {
    return html`
      <film-stack space="s-2">
        ${crumbs}
        <film-cluster justify="space-between" align="baseline" space="s0">
          <film-heading level="1" size="s2">${title}</film-heading>
          ${aside}
        </film-cluster>
      </film-stack>
    `
  }

  // ---- shared pieces ------------------------------------------------------

  /** Selected tags as removable chips, plus a type-ahead to add another. */
  private renderTagFilter (selected: string[], apply: (tags: string[]) => void) {
    const available = this.tags.filter(t => !selected.includes(t.tag))
    const onAdd = (e: Event) => {
      const box = e.target as HTMLElement & { value: string }
      const tag = box.value
      if (!tag) return
      box.value = ''
      apply([...selected, tag])
    }
    return html`
      <film-cluster space="s-1" align="center" class="filter" role="group" aria-label="Tag filter">
        ${selected.map(
          t => html`<film-tag variant="accent" removable @film-remove=${() => apply(selected.filter(s => s !== t))}>#${t}</film-tag>`,
        )}
        ${available.length
          ? html`
              <film-combobox class="add-tag" aria-label="Filter by tag" placeholder="+ tag" @change=${onAdd}>
                ${available.map(t => html`<film-select-option value=${t.tag}>${t.tag} (${t.count})</film-select-option>`)}
              </film-combobox>
            `
          : nothing}
      </film-cluster>
    `
  }

  /** Notes as a sortable table (a list on narrow screens). */
  private renderNoteTable (notes: ListedNote[], caption: string) {
    if (this.narrow) {
      return html`
        <film-list>
          ${notes.map(
            n => html`
              <film-list-item href=${href.note(n.id)}>
                <div class="item">
                  <span class="item-title">${n.title}</span>
                  ${n.snippet ? html`<span class="snippet">${unsafeHTML(n.snippet)}</span>` : nothing}
                  <span class="meta">${n.tags.map(t => `#${t}`).join(' ')} · ${ago(n.modified)}</span>
                </div>
              </film-list-item>
            `,
          )}
        </film-list>
      `
    }
    const byId = new Map(notes.map(n => [n.id, n]))
    const columns: TableColumn[] = [
      {
        key: 'title',
        label: 'Title',
        sortable: true,
        // Cells render inside film-table's shadow root, out of reach of this
        // component's styles, hence the inline ones.
        render: (_v, row) => {
          const n = byId.get(row.id as string)!
          return html`
            <div style="display:flex; flex-direction:column; align-items:flex-start; gap:var(--s-4)">
              <film-link href=${href.note(n.id)}>${n.title}</film-link>
              ${n.snippet
                ? html`<span style="font-size:var(--s-1); line-height:1.4; color:var(--film-color-text-muted)">${unsafeHTML(n.snippet)}</span>`
                : nothing}
            </div>
          `
        },
      },
      {
        key: 'tags',
        label: 'Tags',
        render: (_v, row) => html`<film-cluster space="s-2">${byId.get(row.id as string)!.tags.map(tagLink)}</film-cluster>`,
      },
      {
        key: 'modified',
        label: 'Edited',
        align: 'end',
        sortable: true,
        render: (_v, row) => {
          const iso = byId.get(row.id as string)!.modified
          return html`<time datetime=${iso} title=${dateFmt.format(new Date(iso))}>${ago(iso)}</time>`
        },
      },
    ]
    const rows: TableRow[] = notes.map(n => ({
      id: n.id,
      title: n.title.toLowerCase(),
      tags: n.tags.join(' '),
      modified: new Date(n.modified).getTime(),
    }))
    return html`<film-table aria-label=${caption} row-key="id" .columns=${columns} .rows=${rows}></film-table>`
  }

  // ---- pages --------------------------------------------------------------

  private renderNotesIndex (q: string, tags: string[]) {
    const notes = this.notes
    const title = q ? html`Results for “${q}”` : 'Notes'
    const capped = q && notes?.length === SEARCH_LIMIT
    const count = notes
      ? html`<film-text size="s-1" tone="muted">
          ${capped ? `best ${SEARCH_LIMIT} matches` : `${notes.length} ${notes.length === 1 ? 'note' : 'notes'}`}
        </film-text>`
      : nothing
    let body
    if (!notes) body = html`<film-spinner></film-spinner>`
    else if (!notes.length) {
      body = html`<film-text tone="muted">
        ${q || tags.length ? 'No matching notes.' : html`No notes yet. Create one with <code>memre new</code>.`}
      </film-text>`
    } else body = this.renderNoteTable(notes, q ? 'Search results' : 'Notes')
    return html`
      <film-stack space="s0">
        ${this.pageHeader(title, count)}
        ${this.renderTagFilter(tags, next => this.navigate(href.notes(q, next)))} ${body}
      </film-stack>
    `
  }

  private renderTagsIndex () {
    const columns: TableColumn[] = [
      { key: 'tag', label: 'Tag', sortable: true, render: v => tagLink(v as string) },
      { key: 'count', label: 'Notes', align: 'end', sortable: true },
    ]
    const rows: TableRow[] = this.tags.map(t => ({ tag: t.tag, count: t.count }))
    return html`
      <film-stack space="s0" class="narrow-page">
        ${this.pageHeader('Tags', html`<film-text size="s-1" tone="muted">${this.tags.length} tags</film-text>`)}
        ${this.tags.length
          ? html`<film-table aria-label="Tags" row-key="tag" .columns=${columns} .rows=${rows}></film-table>`
          : html`<film-text tone="muted">No tags yet. Add <code>#tags</code> to a note or <code>tags: [...]</code> to its frontmatter.</film-text>`}
      </film-stack>
    `
  }

  private renderTagPage (tag: string) {
    const notes = this.notes
    // Tags that appear alongside this one, most frequent first.
    const related = new Map<string, number>()
    for (const n of notes ?? []) for (const t of n.tags) if (t !== tag) related.set(t, (related.get(t) ?? 0) + 1)
    const relatedSorted = [...related].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0])).slice(0, 12)
    const crumbs = html`
      <film-breadcrumb label="Breadcrumb">
        <film-breadcrumb-item href=${href.tags()}>Tags</film-breadcrumb-item>
        <film-breadcrumb-item current>#${tag}</film-breadcrumb-item>
      </film-breadcrumb>
    `
    const aside = html`
      <film-cluster space="s0" align="baseline">
        ${notes ? html`<film-text size="s-1" tone="muted">${notes.length} ${notes.length === 1 ? 'note' : 'notes'}</film-text>` : nothing}
        <film-link href=${href.notes('', [tag])}>Filter notes</film-link>
        <film-link href=${href.graph('', [tag])}>Show in graph</film-link>
      </film-cluster>
    `
    return html`
      <film-stack space="s0">
        ${this.pageHeader(`#${tag}`, aside, crumbs)}
        ${relatedSorted.length
          ? html`<film-cluster space="s-1" align="center" class="related">
              <film-text size="s-1" tone="muted">Often with</film-text>
              ${relatedSorted.map(([t, c]) => html`<a class="tag-link" href=${href.tag(t)}><film-tag>#${t} <span class="count">${c}</span></film-tag></a>`)}
            </film-cluster>`
          : nothing}
        ${!notes
          ? html`<film-spinner></film-spinner>`
          : notes.length
            ? this.renderNoteTable(notes, `Notes tagged #${tag}`)
            : html`<film-text tone="muted">No notes have this tag any more.</film-text>`}
      </film-stack>
    `
  }

  private renderNotePage () {
    const d = this.detail
    if (d === 'not-found') return html`<film-alert variant="warning">That note no longer exists.</film-alert>`
    if (!d) return html`<film-spinner></film-spinner>`
    // Filenames can come from anywhere: quoted so a paste can't run anything else.
    const editCmd = editCommand(d.note)
    return html`
      <article>
        <film-stack space="s1">
          <film-cluster space="s-1" align="center" justify="space-between">
            <film-breadcrumb label="Breadcrumb">
              <film-breadcrumb-item href=${href.notes()}>Notes</film-breadcrumb-item>
              <film-breadcrumb-item current>${d.note.title}</film-breadcrumb-item>
            </film-breadcrumb>
            <film-cluster space="s-1" align="center">
              <film-text size="s-1" tone="muted"><time datetime=${d.note.modified}>${dateFmt.format(new Date(d.note.modified))}</time></film-text>
              ${editCmd
                ? html`<film-copy-button value=${editCmd} label="Copy edit command" title=${editCmd}></film-copy-button>`
                : nothing}
            </film-cluster>
          </film-cluster>
          ${d.note.tags.length ? html`<film-cluster space="s-2" align="center">${d.note.tags.map(tagLink)}</film-cluster>` : nothing}
          ${this.renderServings(d)}

          <film-prose class=${d.recipe ? 'prose recipe' : 'prose'}>${unsafeHTML(d.html)}</film-prose>

          ${this.renderRefs('Links to', d.links.map(l => l.note ?? l.slug))} ${this.renderRefs('Linked from', d.backlinks)}
          ${this.renderSimilar(d)}

          <film-text size="s-1" tone="muted" class="path">${d.note.path}</film-text>
        </film-stack>
      </article>
    `
  }

  /** Scale a recipe that declares numeric servings. */
  private renderServings (d: NoteDetail) {
    const base = d.recipe?.base_servings
    if (!base) return nothing
    const current = d.recipe?.servings ?? base
    const onChange = (e: Event) => {
      const n = Math.round(Number((e.target as HTMLInputElement).value))
      if (!Number.isFinite(n) || n < 1 || n === current) return
      this.servings = n === base ? null : n
      this.load()
    }
    const reset = (e: Event) => {
      e.preventDefault()
      this.servings = null
      this.load()
    }
    return html`
      <film-cluster space="s-1" align="end" class="servings">
        <film-number-input label="Servings" min="1" max="100" step="1" .value=${current} @change=${onChange}></film-number-input>
        ${current !== base
          ? html`<film-text size="s-1" tone="muted">scaled from ${base} · <a href="#" @click=${reset}>reset</a></film-text>`
          : nothing}
      </film-cluster>
    `
  }

  private renderSimilar (d: NoteDetail) {
    return html`
      <film-stack space="s-1" class="refs">
        <film-cluster justify="space-between" align="baseline">
          <film-heading level="2" size="s0">Similar notes</film-heading>
          <film-link href=${href.graph(d.note.id)}>Show in graph</film-link>
        </film-cluster>
        ${d.similar.length
          ? html`<ol class="similar">
              ${d.similar.map(
                (s: Similar) => html`
                  <li>
                    <span class="score" title="text ${score(s.text)} · tags ${score(s.tags)}">${score(s.score)}</span>
                    <span>
                      <film-link href=${href.note(s.note.id)}>${s.note.title}</film-link>
                      <span class="why">${why(s)}</span>
                    </span>
                  </li>
                `,
              )}
            </ol>`
          : html`<film-text size="s-1" tone="muted">Nothing similar enough yet.</film-text>`}
      </film-stack>
    `
  }

  /** A list of related notes; plain strings are links to notes that don't exist. */
  private renderRefs (heading: string, refs: (NoteSummary | string)[]) {
    if (!refs.length) return nothing
    return html`
      <film-stack space="s-1" class="refs">
        <film-heading level="2" size="s0">${heading}</film-heading>
        <film-cluster space="s-1">
          ${refs.map(r =>
            typeof r === 'string'
              ? html`<film-link href=${href.missing(r)}><s>${r}</s></film-link>`
              : html`<film-link href=${href.note(r.id)}>${r.title}</film-link>`,
          )}
        </film-cluster>
      </film-stack>
    `
  }

  private renderGraph (focus: string, tags: string[]) {
    const g = this.graph
    const filter = this.renderTagFilter(tags, next => this.navigate(href.graph(focus, next)))
    if (!g) return html`<film-stack space="s0">${this.pageHeader('Graph')} ${filter}<film-spinner></film-spinner></film-stack>`
    const titles = new Map(g.nodes.map(n => [n.id, n.title]))
    const noteCell = (v: unknown) => html`<film-link href=${href.note(v as string)}>${titles.get(v as string)}</film-link>`
    const columns: TableColumn[] = [
      { key: 'a', label: 'Note', render: noteCell },
      { key: 'b', label: 'Note', render: noteCell },
      { key: 'score', label: 'Score', align: 'end', sortable: true, render: v => score(v as number) },
      { key: 'why', label: 'Why' },
    ]
    const rows: TableRow[] = g.edges
      .filter(e => !focus || e.source === focus || e.target === focus)
      .map(e => ({ a: e.source, b: e.target, score: e.score, why: why(e) }))
    const focusTitle = focus ? titles.get(focus) : undefined
    return html`
      <film-stack space="s0">
        ${this.pageHeader(
          'Graph',
          html`<film-text size="s-1" tone="muted">${g.nodes.length} notes · ${g.edges.length} connections</film-text>`,
        )}
        <film-cluster space="s0" align="center" justify="space-between">
          ${filter}
          ${focusTitle
            ? html`<film-text size="s-1">
                Centred on <film-link href=${href.note(focus)}>${focusTitle}</film-link> ·
                <film-link href=${href.graph('', tags)}>clear</film-link>
              </film-text>`
            : nothing}
        </film-cluster>
        <memre-graph
          .data=${g}
          focus-id=${focus}
          @memre-open=${(e: CustomEvent<{ id: string }>) => this.navigate(href.note(e.detail.id))}
        ></memre-graph>
        <film-details
          summary=${focusTitle ? `Connections of “${focusTitle}” as a table (${rows.length})` : `All connections as a table (${rows.length})`}
        >
          <film-table caption="Connections" .columns=${columns} .rows=${rows}></film-table>
        </film-details>
      </film-stack>
    `
  }

  static styles = css`
    :host {
      display: block;
      min-height: 100dvh;
    }

    .topbar {
      position: sticky;
      top: 0;
      z-index: 2;
      padding: var(--s-1) var(--s1);
      background: var(--film-color-surface);
      border-block-end: var(--border-thin) solid var(--film-color-border);
    }
    .topbar-start {
      flex: 1 1 24rem;
    }
    .brand {
      font-weight: 700;
      font-size: var(--s1);
      color: var(--film-color-text);
      text-decoration: none;
    }
    .search {
      flex: 1 1 16rem;
      max-inline-size: 32rem;
    }
    nav film-link[aria-current='page'] {
      font-weight: 700;
      text-decoration: underline;
      text-underline-offset: 0.3em;
    }

    main {
      box-sizing: border-box;
      max-inline-size: 72rem;
      margin-inline: auto;
      padding: var(--s1) var(--s2) var(--s3);
    }
    @media (max-width: 48rem) {
      /* The bar wraps to three rows on phones; let it scroll away. */
      .topbar {
        position: static;
        padding-inline: var(--s0);
      }
      main {
        padding-inline: var(--s0);
      }
    }
    .narrow-page {
      max-inline-size: 36rem;
    }

    .filter .add-tag {
      inline-size: 12rem;
    }
    .tag-link {
      text-decoration: none;
      border-radius: var(--s-3);
    }
    .tag-link:focus-visible {
      outline: 2px solid var(--film-color-focus);
      outline-offset: 2px;
    }
    .count {
      opacity: 0.6;
      font-size: 0.85em;
    }
    .related {
      padding-block-end: var(--s-2);
    }

    .item {
      display: flex;
      flex-direction: column;
      gap: var(--s-4);
      min-width: 0;
    }
    .item-title {
      font-weight: 600;
    }
    .snippet,
    .meta {
      font-size: var(--s-1);
      color: var(--film-color-text-muted);
    }
    .snippet b {
      color: var(--film-color-text);
    }
    time {
      white-space: nowrap;
    }
    film-copy-button {
      font-size: var(--s-1);
    }

    article {
      max-inline-size: 75ch;
      margin-inline: auto;
    }
    /* One step below film-prose's default (--s4) for the note title. */
    .prose h1 {
      font-size: var(--s3);
    }
    /* film-prose styles its direct children; these reach further in. */
    .prose a {
      color: var(--film-color-link);
    }
    .prose a[href^='#/missing/'] {
      text-decoration-style: dashed;
      color: var(--film-color-text-muted);
    }
    .prose pre {
      overflow-x: auto;
      padding: var(--s0);
      background: var(--film-color-surface);
      border: var(--border-thin) solid var(--film-color-border);
    }
    .prose :not(pre) > code {
      padding: 0.1em 0.3em;
      background: var(--film-color-surface);
    }
    .prose table {
      border-collapse: collapse;
    }
    .prose th,
    .prose td {
      padding: var(--s-2) var(--s-1);
      border: var(--border-thin) solid var(--film-color-border);
    }
    .prose img {
      max-width: 100%;
    }
    /* Recipes (classes come from the server; see recipe.rs). Section
       headings sit well below film-prose's h2 so the title stays in charge. */
    .recipe h2 {
      font-size: var(--s1);
    }
    .recipe h3 {
      font-size: var(--s0);
    }
    /* Recipes (classes come from the server; see recipe.rs). */
    .recipe .recipe-meta {
      color: var(--film-color-text-muted);
    }
    .recipe .ingredients {
      columns: 2 14rem;
      column-gap: var(--s2);
      padding-inline-start: var(--s1);
    }
    .recipe .ingredients li {
      break-inside: avoid;
    }
    .recipe .qty,
    .recipe .note {
      color: var(--film-color-text-muted);
    }
    .recipe .ingredients .qty {
      font-variant-numeric: tabular-nums;
      font-weight: 600;
      color: var(--film-color-text);
    }
    .recipe .ingredient {
      font-weight: 600;
    }
    .recipe .cookware {
      font-style: italic;
    }
    .recipe .timer {
      padding: 0 0.25em;
      border: var(--border-thin) solid var(--film-color-border);
      background: var(--film-color-surface);
      white-space: nowrap;
    }
    .recipe .steps li + li {
      margin-block-start: var(--s-1);
    }
    .servings film-number-input {
      inline-size: 8rem;
    }
    .servings a {
      color: var(--film-color-link);
    }
    .refs {
      padding-block-start: var(--s0);
      border-block-start: var(--border-thin) solid var(--film-color-border);
    }
    .path {
      overflow-wrap: anywhere;
    }
    .similar {
      margin: 0;
      padding: 0;
      list-style: none;
      display: flex;
      flex-direction: column;
      gap: var(--s-2);
    }
    .similar li {
      display: flex;
      gap: var(--s-1);
      align-items: baseline;
    }
    .similar .score {
      font-variant-numeric: tabular-nums;
      font-size: var(--s-1);
      color: var(--film-color-text-muted);
      min-width: 2.5em;
    }
    .why {
      display: block;
      font-size: var(--s-1);
      color: var(--film-color-text-muted);
    }
    memre-graph {
      height: max(20rem, calc(100dvh - 16rem));
    }
  `
}

customElements.define('memre-app', MemreApp)

declare global {
  interface HTMLElementTagNameMap {
    'memre-app': MemreApp
  }
}
