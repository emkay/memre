import { LitElement, css, html, nothing } from 'lit'
import { listNotes, type ListedNote } from '../api.ts'
import '../components/note-table.ts'
import { countNotes } from '../format.ts'
import { Loader } from '../loader.ts'
import { href } from '../routes.ts'
import { loadError, pageHeader, pageStyles, tagLink } from '../ui.ts'

/** Tags that appear alongside `tag`, most frequent first (at most `limit`). */
function relatedTags (notes: ListedNote[], tag: string, limit = 12): [string, number][] {
  const counts = new Map<string, number>()
  for (const n of notes) for (const t of n.tags) if (t !== tag) counts.set(t, (counts.get(t) ?? 0) + 1)
  return [...counts].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0])).slice(0, limit)
}

/** `#/tags/<tag>`: one tag's notes and the tags they also carry. */
export class TagPage extends LitElement {
  static properties = {
    tag: { type: String },
    refresh: { type: Number },
  }

  declare tag: string
  /** Bumped when notes change on disk. */
  declare refresh: number

  private notes = new Loader(this, signal => listNotes('', [this.tag], signal), () => [this.tag, this.refresh])

  constructor () {
    super()
    this.tag = ''
    this.refresh = 0
  }

  render () {
    const notes = this.notes.value
    const related = notes ? relatedTags(notes, this.tag) : []
    const aside = html`
      <film-cluster space="s0" align="baseline">
        ${notes ? html`<film-text size="s-1" tone="muted">${countNotes(notes.length)}</film-text>` : nothing}
        <film-link href=${href.notes('', [this.tag])}>Filter notes</film-link>
        <film-link href=${href.graph('', [this.tag])}>Show in graph</film-link>
      </film-cluster>
    `
    return html`
      <film-stack space="s0">
        <film-stack space="s-2">
          <film-breadcrumb label="Breadcrumb">
            <film-breadcrumb-item href=${href.tags()}>Tags</film-breadcrumb-item>
            <film-breadcrumb-item current>#${this.tag}</film-breadcrumb-item>
          </film-breadcrumb>
          ${pageHeader(`#${this.tag}`, aside)}
        </film-stack>
        ${related.length
          ? html`<film-cluster space="s-1" align="center" class="related">
              <film-text size="s-1" tone="muted">Often with</film-text>
              ${related.map(([t, c]) => tagLink(t, c))}
            </film-cluster>`
          : nothing}
        ${loadError(this.notes)}
        ${!notes
          ? html`<film-spinner></film-spinner>`
          : notes.length
            ? html`<memre-note-table .notes=${notes} label="Notes tagged #${this.tag}"></memre-note-table>`
            : html`<film-text tone="muted">No notes have this tag any more.</film-text>`}
      </film-stack>
    `
  }

  static styles = [
    pageStyles,
    css`
      .related {
        padding-block-end: var(--s-2);
      }
    `,
  ]
}

customElements.define('memre-tag-page', TagPage)
