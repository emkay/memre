import { LitElement, css, html, nothing } from 'lit'
import { unsafeHTML } from 'lit/directives/unsafe-html.js'
import type { TableColumn, TableRow } from '@mk/film/data/table'
import type { ListedNote } from '../api.ts'
import { ago, dateFmt, day } from '../format.ts'
import { href } from '../routes.ts'
import { pageStyles, tagLink } from '../ui.ts'

const narrowQuery = window.matchMedia('(max-width: 48rem)')

/**
 * Notes as a sortable table (title, tags, edited), or a simple list on
 * narrow screens. Search snippets, when present, show under the title.
 */
export class NoteTable extends LitElement {
  static properties = {
    notes: { attribute: false },
    label: { type: String },
    narrow: { state: true },
  }

  declare notes: ListedNote[]
  declare label: string
  declare narrow: boolean

  constructor () {
    super()
    this.notes = []
    this.label = 'Notes'
    this.narrow = narrowQuery.matches
  }

  private onNarrowChange = () => (this.narrow = narrowQuery.matches)

  connectedCallback () {
    super.connectedCallback()
    narrowQuery.addEventListener('change', this.onNarrowChange)
  }

  disconnectedCallback () {
    super.disconnectedCallback()
    narrowQuery.removeEventListener('change', this.onNarrowChange)
  }

  render () {
    return this.narrow ? this.renderList() : this.renderTable()
  }

  private renderList () {
    return html`
      <film-list aria-label=${this.label}>
        ${this.notes.map(
          n => html`
            <film-list-item href=${href.note(n.id)}>
              <div class="item">
                <span class="item-title">${n.title}</span>
                ${n.snippet ? html`<span class="snippet">${unsafeHTML(n.snippet)}</span>` : nothing}
                <span class="meta">
                  ${[n.tags.map(t => `#${t}`).join(' '), n.created && `created ${day(n.created)}`, `updated ${ago(n.modified)}`].filter(Boolean).join(' · ')}
                </span>
              </div>
            </film-list-item>
          `,
        )}
      </film-list>
    `
  }

  private renderTable () {
    const byId = new Map(this.notes.map(n => [n.id, n]))
    const note = (row: TableRow) => byId.get(row.id as string)!
    // Cells render inside film-table's shadow root, out of reach of this
    // component's styles, hence the inline ones.
    const columns: TableColumn[] = [
      {
        key: 'title',
        label: 'Title',
        sortable: true,
        render: (_v, row) => {
          const n = note(row)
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
        render: (_v, row) => html`<film-cluster space="s-2">${note(row).tags.map(t => tagLink(t))}</film-cluster>`,
      },
      {
        key: 'created',
        label: 'Created',
        align: 'end',
        sortable: true,
        render: (_v, row) => {
          const iso = note(row).created
          return iso
            ? html`<time style="white-space:nowrap" datetime=${iso} title=${dateFmt.format(new Date(iso))}>${day(iso)}</time>`
            : html`<span style="color:var(--film-color-text-muted)">—</span>`
        },
      },
      {
        key: 'modified',
        label: 'Updated',
        align: 'end',
        sortable: true,
        render: (_v, row) => {
          const iso = note(row).modified
          return html`<time style="white-space:nowrap" datetime=${iso} title=${dateFmt.format(new Date(iso))}>${ago(iso)}</time>`
        },
      },
    ]
    // Sortable raw values; the cells above render them nicely.
    const rows: TableRow[] = this.notes.map(n => ({
      id: n.id,
      title: n.title.toLowerCase(),
      tags: n.tags.join(' '),
      // Unknown creation dates sort as oldest.
      created: n.created ? new Date(n.created).getTime() : 0,
      modified: new Date(n.modified).getTime(),
    }))
    return html`<film-table aria-label=${this.label} row-key="id" .columns=${columns} .rows=${rows}></film-table>`
  }

  static styles = [
    pageStyles,
    css`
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
    `,
  ]
}

customElements.define('memre-note-table', NoteTable)

declare global {
  interface HTMLElementTagNameMap {
    'memre-note-table': NoteTable
  }
}
