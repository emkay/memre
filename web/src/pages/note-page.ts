import { LitElement, css, html, nothing } from 'lit'
import { unsafeHTML } from 'lit/directives/unsafe-html.js'
import { getNote, type NoteDetail, type NoteSummary } from '../api.ts'
import { dateFmt, datesLine, score, why } from '../format.ts'
import { Loader } from '../loader.ts'
import { href } from '../routes.ts'
import { editCommand } from '../shell.ts'
import { loadError, pageStyles, tagLink } from '../ui.ts'

/** `#/note/<id>`: a note or recipe, with its links and similar notes. */
export class NotePage extends LitElement {
  static properties = {
    noteKey: { type: String },
    refresh: { type: Number },
    servings: { state: true },
  }

  /** Id, slug or alias. */
  declare noteKey: string
  /** Bumped when notes change on disk. */
  declare refresh: number
  /** Servings a recipe is scaled to; null for as written. */
  declare servings: number | null

  private note = new Loader(
    this,
    signal => getNote(this.noteKey, signal, this.servings ?? undefined),
    () => [this.noteKey, this.refresh, this.servings],
  )

  constructor () {
    super()
    this.noteKey = ''
    this.refresh = 0
    this.servings = null
  }

  render () {
    if (this.note.notFound) return html`<film-alert variant="warning">That note no longer exists.</film-alert>`
    const d = this.note.value
    if (!d) return html`${loadError(this.note)}<film-spinner></film-spinner>`
    // Filenames can come from anywhere: quoted so a paste can't run anything else.
    const editCmd = editCommand(d.note)
    return html`
      <article>
        <film-stack space="s1">
          ${loadError(this.note)}
          <film-cluster space="s-1" align="center" justify="space-between">
            <film-breadcrumb label="Breadcrumb">
              <film-breadcrumb-item href=${href.notes()}>Notes</film-breadcrumb-item>
              <film-breadcrumb-item current>${d.note.title}</film-breadcrumb-item>
            </film-breadcrumb>
            <film-cluster space="s-1" align="center">
              <film-text size="s-1" tone="muted">
                <span
                  title="${d.note.created ? `Created ${dateFmt.format(new Date(d.note.created))}\n` : ''}Updated ${dateFmt.format(new Date(d.note.modified))}"
                >${datesLine(d.note)}</span>
              </film-text>
              ${editCmd
                ? html`<film-copy-button value=${editCmd} label="Copy edit command" title=${editCmd}></film-copy-button>`
                : nothing}
            </film-cluster>
          </film-cluster>
          ${d.note.tags.length ? html`<film-cluster space="s-2" align="center">${d.note.tags.map(t => tagLink(t))}</film-cluster>` : nothing}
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
      if (Number.isFinite(n) && n >= 1 && n !== current) this.servings = n === base ? null : n
    }
    const reset = (e: Event) => {
      e.preventDefault()
      this.servings = null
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
                s => html`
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

  static styles = [
    pageStyles,
    css`
      article {
        max-inline-size: 75ch;
        margin-inline: auto;
      }
      film-copy-button {
        font-size: var(--s-1);
      }
      .path {
        overflow-wrap: anywhere;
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
    `,
  ]
}

customElements.define('memre-note-page', NotePage)
