// Types mirror the Rust structs in memre-core (`memre openapi` prints the schema).

export interface NoteSummary {
  id: string
  kind: 'markdown' | 'recipe'
  slug: string
  title: string
  tags: string[]
  /** Last change to the file. */
  modified: string
  /** When the note was written (frontmatter `created`), if known. */
  created: string | null
  path: string
}

export interface ListedNote extends NoteSummary {
  /** Search results only: HTML with matches wrapped in <b>. */
  snippet: string | null
  score: number | null
}

export interface LinkRef {
  slug: string
  note: NoteSummary | null
}

/** Why two notes are connected. Scores are 0..1. */
export interface Connection {
  score: number
  /** TF-IDF cosine similarity of the text. */
  text: number
  /** Weighted overlap of tags (rare tags count for more). */
  tags: number
  /** Either note [[links]] to the other. */
  linked: boolean
  shared_tags: string[]
}

export interface Similar extends Connection {
  note: NoteSummary
}

export interface NoteDetail {
  note: NoteSummary
  aliases: string[]
  html: string
  markdown: string
  links: LinkRef[]
  backlinks: NoteSummary[]
  similar: Similar[]
  /** Present for Cooklang recipes. */
  recipe: RecipeInfo | null
}

export interface RecipeInfo {
  /** The recipe's own servings, if numeric; scaling needs it. */
  base_servings: number | null
  /** What `html` was scaled to, if it was. */
  servings: number | null
  error: string | null
}

export interface Edge extends Connection {
  source: string
  target: string
}

export interface GraphNode extends NoteSummary {
  degree: number
}

export interface GraphView {
  nodes: GraphNode[]
  edges: Edge[]
}

export interface TagCount {
  tag: string
  count: number
}

export class NotFound extends Error {}

async function get<T>(url: string, signal?: AbortSignal): Promise<T> {
  const res = await fetch(url, { signal })
  if (res.status === 404) throw new NotFound(url)
  if (!res.ok) throw new Error(`${res.status} ${res.statusText}: ${await res.text()}`)
  return res.json() as Promise<T>
}

/** Searches return at most this many (best) matches; plain listings return every note. */
export const SEARCH_LIMIT = 200

export function listNotes(q: string, tags: string[], signal?: AbortSignal): Promise<ListedNote[]> {
  const params = new URLSearchParams()
  if (q.trim()) {
    params.set('q', q.trim())
    params.set('limit', String(SEARCH_LIMIT))
  }
  if (tags.length) params.set('tags', tags.join(','))
  return get(`/api/notes?${params}`, signal)
}

export function getNote(key: string, signal?: AbortSignal, servings?: number): Promise<NoteDetail> {
  const qs = servings ? `?servings=${servings}` : ''
  return get(`/api/notes/${encodeURIComponent(key)}${qs}`, signal)
}

export function getGraph(tags: string[], signal?: AbortSignal): Promise<GraphView> {
  const params = new URLSearchParams()
  if (tags.length) params.set('tags', tags.join(','))
  return get(`/api/graph?${params}`, signal)
}

export function listTags(): Promise<TagCount[]> {
  return get('/api/tags')
}

/** Calls `onChange` whenever notes change on disk. Returns a cleanup function. */
export function subscribe(onChange: () => void): () => void {
  const source = new EventSource('/api/events')
  source.addEventListener('change', onChange)
  return () => source.close()
}
