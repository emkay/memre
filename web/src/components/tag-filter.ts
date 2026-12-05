import { LitElement, css, html, nothing } from 'lit'
import type { TagCount } from '../api.ts'

/**
 * The selected tags as removable chips, plus a type-ahead to add another.
 *
 * @fires tags-change - `detail.tags` is the new selection.
 */
export class TagFilter extends LitElement {
  static properties = {
    tags: { attribute: false },
    selected: { attribute: false },
  }

  /** Every tag, with counts (offered in the type-ahead). */
  declare tags: TagCount[]
  declare selected: string[]

  constructor () {
    super()
    this.tags = []
    this.selected = []
  }

  private emit (tags: string[]) {
    this.dispatchEvent(new CustomEvent('tags-change', { detail: { tags }, bubbles: true, composed: true }))
  }

  private onAdd (e: Event) {
    const box = e.target as HTMLElement & { value: string }
    const tag = box.value
    if (!tag) return
    box.value = ''
    this.emit([...this.selected, tag])
  }

  render () {
    const available = this.tags.filter(t => !this.selected.includes(t.tag))
    return html`
      <film-cluster space="s-1" align="center" role="group" aria-label="Tag filter">
        ${this.selected.map(
          t => html`<film-tag variant="accent" removable @film-remove=${() => this.emit(this.selected.filter(s => s !== t))}>#${t}</film-tag>`,
        )}
        ${available.length
          ? html`
              <film-combobox aria-label="Filter by tag" placeholder="+ tag" @change=${this.onAdd}>
                ${available.map(t => html`<film-select-option value=${t.tag}>${t.tag} (${t.count})</film-select-option>`)}
              </film-combobox>
            `
          : nothing}
      </film-cluster>
    `
  }

  static styles = css`
    :host {
      display: block;
    }
    film-combobox {
      inline-size: 12rem;
    }
  `
}

customElements.define('memre-tag-filter', TagFilter)

declare global {
  interface HTMLElementTagNameMap {
    'memre-tag-filter': TagFilter
  }
}
