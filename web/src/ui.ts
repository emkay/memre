// Shared bits of markup and style for the pages.
import { css, html, nothing } from 'lit'
import { href } from './routes.ts'
import type { Loader } from './loader.ts'

/** A tag that links to its page. */
export const tagLink = (tag: string, count?: number) =>
  html`<a class="tag-link" href=${href.tag(tag)}><film-tag>#${tag}${count === undefined ? nothing : html` <span class="count">${count}</span>`}</film-tag></a>`

/** A page heading with something (counts, actions) on the right. */
export const pageHeader = (title: unknown, aside: unknown = nothing) => html`
  <film-cluster justify="space-between" align="baseline" space="s0">
    <film-heading level="1" size="s2">${title}</film-heading>
    ${aside}
  </film-cluster>
`

/** The loader's error, if any. */
export const loadError = (loader: Loader<unknown>) =>
  loader.error ? html`<film-alert variant="danger">${loader.error}</film-alert>` : nothing

/** Styles every page uses. */
export const pageStyles = css`
  :host {
    display: block;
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
  code {
    font-family: var(--film-font-mono);
  }
`
