// Small formatting helpers shared by the pages.

export const dateFmt = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' })
const dayFmt = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium' })

/** "5 Dec 2026": a creation date, where the time of day doesn't matter. */
export const day = (iso: string) => dayFmt.format(new Date(iso))

/** "Created 5 Dec 2026 · Updated 2 hours ago"; "Created" only when known. */
export function datesLine (note: { created: string | null; modified: string }, now = Date.now()): string {
  const parts = []
  if (note.created) parts.push(`Created ${day(note.created)}`)
  parts.push(`Updated ${ago(note.modified, now)}`)
  return parts.join(' · ')
}

const relFmt = new Intl.RelativeTimeFormat(undefined, { numeric: 'auto' })
const UNITS: [Intl.RelativeTimeFormatUnit, number][] = [
  ['year', 365 * 86400],
  ['month', 30 * 86400],
  ['week', 7 * 86400],
  ['day', 86400],
  ['hour', 3600],
  ['minute', 60],
]

/** "3 days ago", "last year", "now". Rounds toward now, so 18 months is
 *  "last year", not "2 years ago". */
export function ago (iso: string, now = Date.now()): string {
  const secs = (new Date(iso).getTime() - now) / 1000
  for (const [unit, size] of UNITS) {
    if (Math.abs(secs) >= size) return relFmt.format(Math.trunc(secs / size), unit)
  }
  return relFmt.format(0, 'second')
}

/** A 0..1 similarity score, two decimals. */
export const score = (n: number) => n.toFixed(2)

/** Plain-language reason two notes are connected. */
export function why (c: { text: number; linked: boolean; shared_tags: string[] }): string {
  const parts: string[] = []
  if (c.linked) parts.push('linked')
  if (c.shared_tags.length) parts.push(c.shared_tags.map(t => `#${t}`).join(' '))
  if (c.text >= 0.1) parts.push(`similar text (${score(c.text)})`)
  return parts.join(' · ')
}

/** "1 note", "3 notes". */
export const countNotes = (n: number) => `${n} ${n === 1 ? 'note' : 'notes'}`
