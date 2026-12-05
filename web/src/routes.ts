// Hash routes. Filters live in the URL so back/forward and reloads keep them.
//
//   #/                      notes index         #/?q=rust&tags=a,b
//   #/tags                  tag index
//   #/tags/<tag>            one tag
//   #/note/<id>             a note (also what rendered [[wikilinks]] point to)
//   #/missing/<slug>        a [[wikilink]] to a note that doesn't exist
//   #/graph                 graph               #/graph?tags=a   #/graph/<id>

export type Route =
  | { kind: 'notes'; q: string; tags: string[] }
  | { kind: 'tags' }
  | { kind: 'tag'; tag: string }
  | { kind: 'note'; key: string }
  | { kind: 'missing'; slug: string }
  | { kind: 'graph'; focus: string; tags: string[] }

const splitTags = (s: string | null) => (s ?? '').split(',').map(t => t.trim()).filter(Boolean)

/** Decode a URL path segment; a malformed escape (`100%`) is kept as typed. */
function decode (segment: string): string {
  try {
    return decodeURIComponent(segment)
  } catch {
    return segment
  }
}

export function parseRoute (hash: string): Route {
  const [path, query = ''] = hash.replace(/^#/, '').split('?', 2)
  const params = new URLSearchParams(query)
  const parts = path.split('/').filter(Boolean).map(decode)
  switch (parts[0]) {
    case 'tags':
      return parts[1] ? { kind: 'tag', tag: parts[1] } : { kind: 'tags' }
    case 'note':
      if (parts[1]) return { kind: 'note', key: parts[1] }
      break
    case 'missing':
      if (parts[1]) return { kind: 'missing', slug: parts[1] }
      break
    case 'graph':
      return { kind: 'graph', focus: parts[1] ?? '', tags: splitTags(params.get('tags')) }
  }
  return { kind: 'notes', q: params.get('q') ?? '', tags: splitTags(params.get('tags')) }
}

function withQuery (path: string, params: Record<string, string>) {
  const qs = new URLSearchParams(Object.entries(params).filter(([, v]) => v)).toString()
  return qs ? `${path}?${qs}` : path
}

export const href = {
  notes: (q = '', tags: string[] = []) => withQuery('#/', { q, tags: tags.join(',') }),
  tags: () => '#/tags',
  tag: (tag: string) => `#/tags/${encodeURIComponent(tag)}`,
  note: (id: string) => `#/note/${encodeURIComponent(id)}`,
  missing: (slug: string) => `#/missing/${encodeURIComponent(slug)}`,
  graph: (focus = '', tags: string[] = []) =>
    withQuery(focus ? `#/graph/${encodeURIComponent(focus)}` : '#/graph', { tags: tags.join(',') }),
}

/**
 * What a page's data is about. When it changes, the old data must not stay on
 * screen under the new heading. Refining a search or a graph filter keeps the
 * same key, so results stay visible while the new ones load.
 */
export function dataKey (r: Route): string {
  switch (r.kind) {
    case 'tag':
      return `tag:${r.tag}`
    case 'note':
      return `note:${r.key}`
    case 'missing':
      return `missing:${r.slug}`
    default:
      return r.kind
  }
}

/** The top-level section a route belongs to, for the nav. */
export function section (r: Route): 'notes' | 'tags' | 'graph' {
  if (r.kind === 'tags' || r.kind === 'tag') return 'tags'
  if (r.kind === 'graph') return 'graph'
  return 'notes'
}
