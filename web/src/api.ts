// Types mirror the Rust structs in memre-core (`memre openapi` prints the schema).

export interface NoteSummary {
  id: string
  slug: string
  title: string
  tags: string[]
  modified: string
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

export interface NoteDetail {
  note: NoteSummary
  aliases: string[]
  html: string
  markdown: string
  links: LinkRef[]
  backlinks: NoteSummary[]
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

export function listNotes(q: string, tags: string[], signal?: AbortSignal): Promise<ListedNote[]> {
  const params = new URLSearchParams()
  if (q.trim()) params.set('q', q.trim())
  if (tags.length) params.set('tags', tags.join(','))
  return get(`/api/notes?${params}`, signal)
}

export function getNote(key: string, signal?: AbortSignal): Promise<NoteDetail> {
  return get(`/api/notes/${encodeURIComponent(key)}`, signal)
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
