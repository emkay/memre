import { LitElement, css, html } from 'lit'
import type { TableColumn, TableRow } from '@mk/film/data/table'
import type { TagCount } from '../api.ts'
import { pageHeader, pageStyles, tagLink } from '../ui.ts'

/** `#/tags`: every tag with how many notes use it. */
export class TagsPage extends LitElement {
  static properties = {
    tags: { attribute: false },
  }

  /** Loaded by the app shell, which keeps them current. */
  declare tags: TagCount[]

  constructor () {
    super()
    this.tags = []
  }

  render () {
    const columns: TableColumn[] = [
      { key: 'tag', label: 'Tag', sortable: true, render: v => tagLink(v as string) },
      { key: 'count', label: 'Notes', align: 'end', sortable: true },
    ]
    const rows: TableRow[] = this.tags.map(t => ({ tag: t.tag, count: t.count }))
    return html`
      <film-stack space="s0">
        ${pageHeader('Tags', html`<film-text size="s-1" tone="muted">${this.tags.length} tags</film-text>`)}
        ${this.tags.length
          ? html`<film-table aria-label="Tags" row-key="tag" .columns=${columns} .rows=${rows}></film-table>`
          : html`<film-text tone="muted">
              No tags yet. Add <code>#tags</code> to a note or <code>tags: [...]</code> to its frontmatter.
            </film-text>`}
      </film-stack>
    `
  }

  static styles = [
    pageStyles,
    css`
      film-stack {
        max-inline-size: 36rem;
      }
    `,
  ]
}

customElements.define('memre-tags-page', TagsPage)
