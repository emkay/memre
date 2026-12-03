import { LitElement, css, html, nothing } from 'lit'
import { unsafeHTML } from 'lit/directives/unsafe-html.js'
import './memre-graph.ts'
import {
  NotFound,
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
import type { TableColumn, TableRow } from '@mk/film/data/table'

type Route =
  | { kind: 'home' }
  | { kind: 'note'; key: string }
  | { kind: 'missing'; slug: string }
  | { kind: 'graph'; focus: string }

function parseRoute(hash: string): Route {
  if (hash === '#/graph') return { kind: 'graph', focus: '' }
  const [, kind, rest] = hash.match(/^#\/(note|missing|graph)\/(.+)$/) ?? []
  if (kind === 'note') return { kind: 'note', key: decodeURIComponent(rest) }
  if (kind === 'missing') return { kind: 'missing', slug: decodeURIComponent(rest) }
  if (kind === 'graph') return { kind: 'graph', focus: decodeURIComponent(rest) }
  return { kind: 'home' }
}

const noteHref = (id: string) => `#/note/${encodeURIComponent(id)}`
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

export class MemreApp extends LitElement {
  static properties = {
    query: { state: true },
    selectedTags: { state: true },
    notes: { state: true },
    tags: { state: true },
    route: { state: true },
    detail: { state: true },
    error: { state: true },
    narrow: { state: true },
    graph: { state: true },
  }

  declare query: string
  declare selectedTags: string[]
  declare notes: ListedNote[]
  declare tags: TagCount[]
  declare route: Route
  declare detail: NoteDetail | null | 'not-found'
  declare error: string
  /** Phone-sized viewport: show one pane at a time instead of a split. */
  declare narrow: boolean
  declare graph: GraphView | null

  private unsubscribe?: () => void
  private searchTimer?: number
  private listAbort?: AbortController
  private noteAbort?: AbortController
  private graphAbort?: AbortController
  private narrowQuery = window.matchMedia('(max-width: 48rem)')

  constructor () {
    super()
    this.query = ''
    this.selectedTags = []
    this.notes = []
    this.tags = []
    this.route = parseRoute(location.hash)
    this.detail = null
    this.error = ''
    this.narrow = this.narrowQuery.matches
    this.graph = null
  }

  connectedCallback () {
    super.connectedCallback()
    window.addEventListener('hashchange', this.onHashChange)
    window.addEventListener('keydown', this.onKeyDown)
    this.narrowQuery.addEventListener('change', this.onNarrowChange)
    this.unsubscribe = subscribe(() => this.refreshAll())
    this.refreshAll()
  }

  disconnectedCallback () {
    super.disconnectedCallback()
    window.removeEventListener('hashchange', this.onHashChange)
    window.removeEventListener('keydown', this.onKeyDown)
    this.narrowQuery.removeEventListener('change', this.onNarrowChange)
    this.unsubscribe?.()
  }

  private onHashChange = () => {
    const wasGraph = this.route.kind === 'graph'
    this.route = parseRoute(location.hash)
    this.loadNote()
    if (this.route.kind === 'graph' && !wasGraph) this.loadGraph()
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

  private refreshAll () {
    this.loadList()
    this.loadNote()
    this.loadGraph()
    listTags().then(t => (this.tags = t), this.fail)
  }

  private fail = (e: unknown) => {
    if (e instanceof DOMException && e.name === 'AbortError') return
    this.error = e instanceof Error ? e.message : String(e)
  }

  private loadList () {
    this.listAbort?.abort()
    this.listAbort = new AbortController()
    listNotes(this.query, this.selectedTags, this.listAbort.signal).then(n => {
      this.notes = n
      this.error = ''
    }, this.fail)
  }

  private loadNote () {
    this.noteAbort?.abort()
    const route = this.route
    if (route.kind !== 'note') {
      this.detail = null
      return
    }
    this.noteAbort = new AbortController()
    getNote(route.key, this.noteAbort.signal).then(
      d => (this.detail = d),
      e => (e instanceof NotFound ? (this.detail = 'not-found') : this.fail(e)),
    )
  }

  /** The graph is only fetched while it's on screen. */
  private loadGraph () {
    if (this.route.kind !== 'graph') return
    this.graphAbort?.abort()
    this.graphAbort = new AbortController()
    getGraph(this.selectedTags, this.graphAbort.signal).then(g => (this.graph = g), this.fail)
  }

  private onSearchInput (e: Event) {
    this.query = (e.target as HTMLInputElement).value ?? ''
    clearTimeout(this.searchTimer)
    this.searchTimer = window.setTimeout(() => this.loadList(), 120)
  }

  private toggleTag (tag: string) {
    this.selectedTags = this.selectedTags.includes(tag)
      ? this.selectedTags.filter(t => t !== tag)
      : [...this.selectedTags, tag]
    this.loadList()
    this.loadGraph()
  }

  render () {
    if (this.narrow) {
      return this.route.kind === 'home'
        ? this.renderSidebar()
        : this.renderMainPane(html`<film-link href="#/">← All notes</film-link>`)
    }
    return html`
      <film-split-panel position="30" min="18" max="60">
        ${this.renderSidebar('start')} ${this.renderMainPane(nothing, 'end')}
      </film-split-panel>
    `
  }

  private renderSidebar (slot?: string) {
    return html`
      <section slot=${slot ?? nothing} class="pane sidebar" aria-label="Notes">
        <film-stack space="s0">
          <nav aria-label="Views">
            <film-cluster space="s0">
              <film-link href="#/" aria-current=${this.route.kind === 'graph' ? 'false' : 'page'}>Notes</film-link>
              <film-link href="#/graph" aria-current=${this.route.kind === 'graph' ? 'page' : 'false'}>Graph</film-link>
            </film-cluster>
          </nav>
          <film-search
            label="Search notes"
            placeholder="Search…  ( / )"
            .value=${this.query}
            @input=${this.onSearchInput}
            @film-search=${this.onSearchInput}
          ></film-search>
          ${this.renderTagFilter()} ${this.renderList()}
        </film-stack>
      </section>
    `
  }

  private renderMainPane (header: unknown, slot?: string) {
    return html`
      <main slot=${slot ?? nothing} class="pane">
        <film-stack space="s0">
          ${header}
          ${this.error ? html`<film-alert variant="danger">${this.error}</film-alert>` : nothing}
          ${this.renderMain()}
        </film-stack>
      </main>
    `
  }

  private renderTagFilter () {
    if (!this.tags.length) return nothing
    return html`
      <film-cluster space="s-2" role="group" aria-label="Filter by tag">
        ${this.tags.map(({ tag, count }) => {
          const on = this.selectedTags.includes(tag)
          return html`
            <button class="tag-toggle" aria-pressed=${on} @click=${() => this.toggleTag(tag)}>
              <film-tag variant=${on ? 'accent' : 'neutral'}>#${tag} <span class="count">${count}</span></film-tag>
            </button>
          `
        })}
      </film-cluster>
    `
  }

  private renderList () {
    const current = this.detail && this.detail !== 'not-found' ? this.detail.note.id : null
    if (!this.notes.length) {
      return html`<film-text tone="muted">${this.query || this.selectedTags.length ? 'No matching notes.' : 'No notes yet. Create one with `memre new`.'}</film-text>`
    }
    return html`
      <film-list>
        ${this.notes.map(
          n => html`
            <film-list-item href="#/note/${encodeURIComponent(n.id)}" class=${n.id === current ? 'current' : ''}>
              <div class="item">
                <span class="item-title">${n.title}</span>
                ${n.snippet
                  ? html`<span class="snippet">${unsafeHTML(n.snippet)}</span>`
                  : html`<span class="meta">${dateFmt.format(new Date(n.modified))}</span>`}
              </div>
            </film-list-item>
          `,
        )}
      </film-list>
    `
  }

  private renderMain () {
    const route = this.route
    if (route.kind === 'graph') return this.renderGraph(route.focus)
    if (route.kind === 'missing') {
      return html`
        <film-alert variant="warning">
          There's no note called <code>${route.slug}</code> yet. Create it with
          <code>memre new ${route.slug}</code>.
        </film-alert>
      `
    }
    if (route.kind === 'home') {
      return html`<film-center><film-text tone="muted">Pick a note, or search.</film-text></film-center>`
    }
    if (this.detail === 'not-found') {
      return html`<film-alert variant="warning">That note no longer exists.</film-alert>`
    }
    if (!this.detail) return html`<film-spinner></film-spinner>`
    return this.renderNote(this.detail)
  }

  private renderNote (d: NoteDetail) {
    const editCmd = `memre edit ${d.note.slug}`
    return html`
      <article>
        <film-stack space="s1">
          <film-cluster space="s-1" align="center" justify="space-between">
            <film-cluster space="s-2" align="center">
              ${d.note.tags.map(t => html`<film-tag>#${t}</film-tag>`)}
            </film-cluster>
            <film-cluster space="s-1" align="center">
              <film-text size="s-1" tone="muted">${dateFmt.format(new Date(d.note.modified))}</film-text>
              <film-copy-button value=${editCmd} label="Copy edit command" title=${editCmd}></film-copy-button>
            </film-cluster>
          </film-cluster>

          <film-prose class="prose">${unsafeHTML(d.html)}</film-prose>

          ${this.renderRefs('Links to', d.links.map(l => l.note ?? l.slug))}
          ${this.renderRefs('Linked from', d.backlinks)}
          ${this.renderSimilar(d)}

          <film-text size="s-1" tone="muted" class="path">${d.note.path}</film-text>
        </film-stack>
      </article>
    `
  }

  private renderSimilar (d: NoteDetail) {
    return html`
      <film-stack space="s-1" class="refs">
        <film-cluster justify="space-between" align="baseline">
          <film-heading level="2" size="s0">Similar notes</film-heading>
          <film-link href="#/graph/${encodeURIComponent(d.note.id)}">Show in graph</film-link>
        </film-cluster>
        ${d.similar.length
          ? html`<ol class="similar">
              ${d.similar.map((s: Similar) => html`
                <li>
                  <span class="score" title="text ${score(s.text)} · tags ${score(s.tags)}">${score(s.score)}</span>
                  <span>
                    <film-link href=${noteHref(s.note.id)}>${s.note.title}</film-link>
                    <span class="why">${why(s)}</span>
                  </span>
                </li>
              `)}
            </ol>`
          : html`<film-text size="s-1" tone="muted">Nothing similar enough yet.</film-text>`}
      </film-stack>
    `
  }

  private renderGraph (focus: string) {
    const g = this.graph
    if (!g) return html`<film-spinner></film-spinner>`
    const titles = new Map(g.nodes.map(n => [n.id, n.title]))
    const noteCell = (v: unknown) => html`<film-link href=${noteHref(v as string)}>${titles.get(v as string)}</film-link>`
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
        <film-cluster justify="space-between" align="baseline">
          <film-heading level="1" size="s2">Graph</film-heading>
          <film-text size="s-1" tone="muted">
            ${g.nodes.length} notes · ${g.edges.length} connections${this.selectedTags.length ? ` · tagged ${this.selectedTags.map(t => `#${t}`).join(' ')}` : ''}
          </film-text>
        </film-cluster>
        ${focusTitle
          ? html`<film-text size="s-1">Centred on <film-link href=${noteHref(focus)}>${focusTitle}</film-link> · <film-link href="#/graph">clear</film-link></film-text>`
          : nothing}
        <memre-graph
          .data=${g}
          focus-id=${focus}
          @memre-open=${(e: CustomEvent<{ id: string }>) => (location.hash = noteHref(e.detail.id))}
        ></memre-graph>
        <film-details summary=${focusTitle ? `Connections of “${focusTitle}” as a table (${rows.length})` : `All connections as a table (${rows.length})`}>
          <film-table caption="Connections" .columns=${columns} .rows=${rows}></film-table>
        </film-details>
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
              ? html`<film-link href="#/missing/${encodeURIComponent(r)}"><s>${r}</s></film-link>`
              : html`<film-link href="#/note/${encodeURIComponent(r.id)}">${r.title}</film-link>`,
          )}
        </film-cluster>
      </film-stack>
    `
  }

  static styles = css`
    :host {
      display: block;
      height: 100%;
    }
    film-split-panel {
      height: 100%;
    }
    .pane {
      box-sizing: border-box;
      height: 100%;
      overflow: auto;
      padding: var(--s1);
    }
    .sidebar {
      background: var(--film-color-surface);
    }
    main {
      padding-inline: var(--s2);
    }
    @media (max-width: 48rem) {
      main {
        padding-inline: var(--s0);
      }
    }
    film-copy-button {
      font-size: var(--s-1);
    }

    .tag-toggle {
      all: unset;
      cursor: pointer;
      border-radius: var(--s-3);
    }
    .tag-toggle:focus-visible {
      outline: 2px solid var(--film-color-focus);
      outline-offset: 2px;
    }
    .count {
      opacity: 0.6;
      font-size: 0.85em;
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
    .current .item-title {
      color: var(--film-color-primary);
    }
    .snippet,
    .meta {
      font-size: var(--s-1);
      color: var(--film-color-text-muted);
    }
    .snippet b {
      color: var(--film-color-text);
    }

    article {
      max-inline-size: 75ch;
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
    .refs {
      padding-block-start: var(--s0);
      border-block-start: var(--border-thin) solid var(--film-color-border);
    }
    .path {
      overflow-wrap: anywhere;
    }
    nav film-link[aria-current='page'] {
      font-weight: 700;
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
      height: max(20rem, calc(100dvh - 12rem));
    }
  `
}

customElements.define('memre-app', MemreApp)

declare global {
  interface HTMLElementTagNameMap {
    'memre-app': MemreApp
  }
}
