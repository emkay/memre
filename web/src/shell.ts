// Building shell commands for the user to copy and paste. Note filenames and
// ids come from files that may have come from anywhere, so nothing goes into
// a command unquoted.

/** memre's own ids: ULIDs (Crockford base32, 26 characters). */
const ULID = /^[0-9A-HJKMNP-TV-Z]{26}$/

/** Plain words that need no quoting in any POSIX shell. */
const SAFE = /^[A-Za-z0-9._\/+@%=:,-]+$/

/** Characters a terminal could act on even inside quotes (escapes, newlines…). */
// eslint-disable-next-line no-control-regex
const CONTROL = /[\u0000-\u001f\u007f-\u009f]/

/** Quote `s` as one POSIX shell word: 'it'\''s' style. */
export function shellQuote (s: string): string {
  if (s !== '' && SAFE.test(s)) return s
  return `'${s.replaceAll("'", `'\\''`)}'`
}

/** `s` as a quoted positional argument; `--` first if it could pass for a flag. */
function arg (s: string): string {
  return s.startsWith('-') ? `-- ${shellQuote(s)}` : shellQuote(s)
}

/**
 * The command to edit a note, safe to paste into a terminal, or null if
 * there isn't one. Prefers the readable slug (quoted as needed); falls back
 * to the id when the slug contains control characters.
 */
export function editCommand (note: { slug: string; id: string }): string | null {
  if (!CONTROL.test(note.slug)) return `memre edit ${arg(note.slug)}`
  if (ULID.test(note.id)) return `memre edit ${note.id}`
  return null
}

/** The command to create a note called `name`, or null if it can't be shown safely. */
export function newCommand (name: string): string | null {
  return CONTROL.test(name) ? null : `memre new ${arg(name)}`
}
