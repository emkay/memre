import { LitElement, css, html, nothing } from 'lit'
import type { TableColumn, TableRow } from '@mk/film/data/table'
import { getGraph, type GraphView, type TagCount } from '../api.ts'
import '../components/tag-filter.ts'
import '../memre-graph.ts'
import { score, why } from '../format.ts'
import { Loader } from '../loader.ts'
import { href } from '../routes.ts'
import { loadError, pageHeader, pageStyles } from '../ui.ts'

/** `#/graph[/<id>]`: the similarity graph, optionally centred on a note. */
export class GraphPage extends LitElement {
  static properties = {
    focusId: { type: String },
    filter: { attribute: false },
    tags: { attribute: false },
    refresh: { type: Number },
  }

  /** Note id to centre on ('' for none). */
  declare focusId: string
  /** Only notes with all of these tags. */
  declare filter: string[]
  /** All tags, for the filter's type-ahead. */
  declare tags: TagCount[]
  /** Bumped when notes change on disk. */
  declare refresh: number

  private graph = new Loader(this, signal => getGraph(this.filter, signal), () => [this.filter.join(','), this.refresh])

  constructor () {
    super()
    this.focusId = ''
    this.filter = []
    this.tags = []
    this.refresh = 0
  }

  render () {
    const g = this.graph.value
    const filter = html`
      <memre-tag-filter
        .tags=${this.tags}
        .selected=${this.filter}
        @tags-change=${(e: CustomEvent<{ tags: string[] }>) => (location.hash = href.graph(this.focusId, e.detail.tags))}
      ></memre-tag-filter>
    `
    if (!g) return html`<film-stack space="s0">${pageHeader('Graph')} ${filter} ${loadError(this.graph)}<film-spinner></film-spinner></film-stack>`

    const title = (id: string) => g.nodes.find(n => n.id === id)?.title
    const focusTitle = this.focusId ? title(this.focusId) : undefined
    return html`
      <film-stack space="s0">
        ${pageHeader('Graph', html`<film-text size="s-1" tone="muted">${g.nodes.length} notes · ${g.edges.length} connections</film-text>`)}
        <film-cluster space="s0" align="center" justify="space-between">
          ${filter}
          ${focusTitle
            ? html`<film-text size="s-1">
                Centred on <film-link href=${href.note(this.focusId)}>${focusTitle}</film-link> ·
                <film-link href=${href.graph('', this.filter)}>clear</film-link>
              </film-text>`
            : nothing}
        </film-cluster>
        ${loadError(this.graph)}
        <memre-graph
          .data=${g}
          focus-id=${this.focusId}
          @memre-open=${(e: CustomEvent<{ id: string }>) => (location.hash = href.note(e.detail.id))}
        ></memre-graph>
        ${this.renderTable(g, focusTitle)}
      </film-stack>
    `
  }

  /** The same connections as a table, so nothing depends on hovering. */
  private renderTable (g: GraphView, focusTitle: string | undefined) {
    const titles = new Map(g.nodes.map(n => [n.id, n.title]))
    const noteCell = (v: unknown) => html`<film-link href=${href.note(v as string)}>${titles.get(v as string)}</film-link>`
    const columns: TableColumn[] = [
      { key: 'a', label: 'Note', render: noteCell },
      { key: 'b', label: 'Note', render: noteCell },
      { key: 'score', label: 'Score', align: 'end', sortable: true, render: v => score(v as number) },
      { key: 'why', label: 'Why' },
    ]
    const rows: TableRow[] = g.edges
      .filter(e => !this.focusId || e.source === this.focusId || e.target === this.focusId)
      .map(e => ({ a: e.source, b: e.target, score: e.score, why: why(e) }))
    const summary = focusTitle
      ? `Connections of “${focusTitle}” as a table (${rows.length})`
      : `All connections as a table (${rows.length})`
    return html`
      <film-details summary=${summary}>
        <film-table caption="Connections" .columns=${columns} .rows=${rows}></film-table>
      </film-details>
    `
  }

  static styles = [
    pageStyles,
    css`
      memre-graph {
        height: max(20rem, calc(100dvh - 16rem));
      }
    `,
  ]
}

customElements.define('memre-graph-page', GraphPage)
