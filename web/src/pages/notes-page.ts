import { LitElement, html, nothing } from 'lit'
import { SEARCH_LIMIT, listNotes, type TagCount } from '../api.ts'
import '../components/note-table.ts'
import '../components/tag-filter.ts'
import { countNotes } from '../format.ts'
import { Loader } from '../loader.ts'
import { href } from '../routes.ts'
import { loadError, pageHeader, pageStyles } from '../ui.ts'

/** `#/`: every note, or search results, filtered by tags. */
export class NotesPage extends LitElement {
  static properties = {
    q: { type: String },
    filter: { attribute: false },
    tags: { attribute: false },
    refresh: { type: Number },
  }

  /** The search query ('' lists every note, newest first). */
  declare q: string
  /** Tags every listed note must have. */
  declare filter: string[]
  /** All tags, for the filter's type-ahead. */
  declare tags: TagCount[]
  /** Bumped when notes change on disk. */
  declare refresh: number

  private notes = new Loader(
    this,
    signal => listNotes(this.q, this.filter, signal),
    () => [this.q, this.filter.join(','), this.refresh],
  )

  constructor () {
    super()
    this.q = ''
    this.filter = []
    this.tags = []
    this.refresh = 0
  }

  render () {
    const notes = this.notes.value
    const capped = this.q && notes?.length === SEARCH_LIMIT
    const count = notes
      ? html`<film-text size="s-1" tone="muted">${capped ? `best ${SEARCH_LIMIT} matches` : countNotes(notes.length)}</film-text>`
      : nothing
    return html`
      <film-stack space="s0">
        ${pageHeader(this.q ? html`Results for “${this.q}”` : 'Notes', count)}
        <memre-tag-filter
          .tags=${this.tags}
          .selected=${this.filter}
          @tags-change=${(e: CustomEvent<{ tags: string[] }>) => (location.hash = href.notes(this.q, e.detail.tags))}
        ></memre-tag-filter>
        ${loadError(this.notes)} ${this.renderBody()}
      </film-stack>
    `
  }

  private renderBody () {
    const notes = this.notes.value
    if (!notes) return html`<film-spinner></film-spinner>`
    if (!notes.length) {
      return html`<film-text tone="muted">
        ${this.q || this.filter.length ? 'No matching notes.' : html`No notes yet. Create one with <code>memre new</code>.`}
      </film-text>`
    }
    return html`<memre-note-table .notes=${notes} label=${this.q ? 'Search results' : 'Notes'}></memre-note-table>`
  }

  static styles = pageStyles
}

customElements.define('memre-notes-page', NotesPage)
