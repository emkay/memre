import { test } from 'node:test'
import assert from 'node:assert/strict'
import { ago, datesLine } from './format.ts'

const now = Date.parse('2026-12-05T18:00:00Z')

test('ago is relative to now', () => {
  assert.match(ago('2026-12-05T16:00:00Z', now), /2 hours ago/)
  assert.match(ago('2026-12-02T18:00:00Z', now), /3 days ago/)
  // 18 months is a year and a half, not two years.
  assert.match(ago('2025-06-01T12:00:00Z', now), /last year|1 year ago/)
})

test('datesLine shows created when known, updated always', () => {
  const line = datesLine({ created: '2026-12-01T09:00:00Z', modified: '2026-12-05T16:00:00Z' }, now)
  assert.match(line, /^Created .*2026 · Updated 2 hours ago$/)
  assert.equal(datesLine({ created: null, modified: '2026-12-05T16:00:00Z' }, now), 'Updated 2 hours ago')
})
