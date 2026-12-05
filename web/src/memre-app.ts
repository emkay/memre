import { LitElement, css, html, nothing } from 'lit'
import { keyed } from 'lit/directives/keyed.js'
import { listTags, subscribe, type TagCount } from './api.ts'
import './pages/graph-page.ts'
import './pages/note-page.ts'
import './pages/notes-page.ts'
import './pages/tag-page.ts'
import './pages/tags-page.ts'
import { dataKey, href, parseRoute, section, type Route } from './routes.ts'
import { newCommand } from './shell.ts'

/**
 * The app shell: top bar, routing, and the data every page shares (the tag
 * list and a refresh counter). Each page loads its own data.
 */
export class MemreApp extends LitElement {
  static properties = {
    route: { state: true },
    tags: { state: true },
    refresh: { state: true },
    error: { state: true },
  }

  declare route: Route
  declare tags: TagCount[]
  /** Bumped whenever notes change on disk; pages re-fetch when it changes. */
  declare refresh: number
  declare error: string

  private unsubscribe?: () => void
  private searchTimer?: number

  constructor () {
    super()
    this.route = parseRoute(location.hash)
    this.tags = []
    this.refresh = 0
    this.error = ''
  }

  connectedCallback () {
    super.connectedCallback()
    window.addEventListener('hashchange', this.onHashChange)
    window.addEventListener('keydown', this.onKeyDown)
    this.unsubscribe = subscribe(() => {
      this.refresh++
      this.loadTags()
    })
    this.loadTags()
  }

  disconnectedCallback () {
    super.disconnectedCallback()
    window.removeEventListener('hashchange', this.onHashChange)
    window.removeEventListener('keydown', this.onKeyDown)
    this.unsubscribe?.()
  }

  private loadTags () {
    listTags().then(
      tags => {
        this.tags = tags
        this.error = ''
      },
      e => (this.error = e instanceof Error ? e.message : String(e)),
    )
  }

  private onHashChange = () => {
    const prev = this.route
    this.route = parseRoute(location.hash)
    if (dataKey(prev) !== dataKey(this.route)) window.scrollTo(0, 0)
  }

  /** `/` focuses search, like most tools. */
  private onKeyDown = (e: KeyboardEvent) => {
    if (e.key !== '/' || e.ctrlKey || e.metaKey || e.altKey) return
    const target = e.composedPath()[0] as HTMLElement | undefined
    if (target?.closest?.('input, textarea, [contenteditable]')) return
    e.preventDefault()
    this.renderRoot.querySelector<HTMLElement>('film-search')?.focus()
  }

  private onSearchInput (e: Event) {
    const q = (e.target as HTMLInputElement).value ?? ''
    clearTimeout(this.searchTimer)
    this.searchTimer = window.setTimeout(() => {
      const target = href.notes(q, this.route.kind === 'notes' ? this.route.tags : [])
      if (this.route.kind === 'notes') {
        // Refining a search replaces the history entry rather than adding one per keystroke.
        history.replaceState(null, '', target)
        this.onHashChange()
      } else {
        location.hash = target
      }
    }, 150)
  }

  render () {
    const current = section(this.route)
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
              .value=${this.route.kind === 'notes' ? this.route.q : ''}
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
        ${this.error ? html`<film-alert variant="danger">${this.error}</film-alert>` : nothing}
        ${keyed(dataKey(this.route), this.renderPage())}
      </main>
    `
  }

  /** The current page. `keyed` gives each subject (each tag, each note) a
   *  fresh element, so one page's data never shows under another's heading. */
  private renderPage () {
    const r = this.route
    switch (r.kind) {
      case 'notes':
        return html`<memre-notes-page .q=${r.q} .filter=${r.tags} .tags=${this.tags} .refresh=${this.refresh}></memre-notes-page>`
      case 'tags':
        return html`<memre-tags-page .tags=${this.tags}></memre-tags-page>`
      case 'tag':
        return html`<memre-tag-page .tag=${r.tag} .refresh=${this.refresh}></memre-tag-page>`
      case 'note':
        return html`<memre-note-page .noteKey=${r.key} .refresh=${this.refresh}></memre-note-page>`
      case 'graph':
        return html`<memre-graph-page .focusId=${r.focus} .filter=${r.tags} .tags=${this.tags} .refresh=${this.refresh}></memre-graph-page>`
      case 'missing': {
        // The slug comes from the URL, so the command is quoted like any other.
        const cmd = newCommand(r.slug)
        return html`
          <film-alert variant="warning">
            There's no note called <code>${r.slug}</code> yet.${cmd ? html` Create it with <code>${cmd}</code>.` : nothing}
          </film-alert>
        `
      }
    }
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
  `
}

customElements.define('memre-app', MemreApp)

declare global {
  interface HTMLElementTagNameMap {
    'memre-app': MemreApp
  }
}
