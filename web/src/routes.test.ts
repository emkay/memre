import { test } from 'node:test'
import assert from 'node:assert/strict'
import { dataKey, href, parseRoute } from './routes.ts'

test('routes round-trip through href', () => {
  assert.deepEqual(parseRoute(href.notes('rust code', ['a', 'b'])), { kind: 'notes', q: 'rust code', tags: ['a', 'b'] })
  assert.deepEqual(parseRoute(href.tag('c++')), { kind: 'tag', tag: 'c++' })
  assert.deepEqual(parseRoute(href.note('01ABC')), { kind: 'note', key: '01ABC' })
  assert.deepEqual(parseRoute(href.graph('X', ['web'])), { kind: 'graph', focus: 'X', tags: ['web'] })
  assert.deepEqual(parseRoute(''), { kind: 'notes', q: '', tags: [] })
})

// Code review bug 1: a malformed escape used to throw and freeze routing.
test('malformed percent escapes do not throw', () => {
  for (const hash of ['#/note/100%', '#/tags/%E0', '#/missing/%zz', '#/%']) {
    assert.doesNotThrow(() => parseRoute(hash), hash)
  }
  assert.deepEqual(parseRoute('#/note/100%'), { kind: 'note', key: '100%' })
  assert.deepEqual(parseRoute('#/note/a%20b%'), { kind: 'note', key: 'a%20b%' })
})

// Code review bug 6: data is dropped when the page's subject changes.
test('dataKey changes with the subject, not with filters', () => {
  assert.notEqual(dataKey(parseRoute('#/tags/rust')), dataKey(parseRoute('#/tags/web')))
  assert.notEqual(dataKey(parseRoute('#/note/A')), dataKey(parseRoute('#/note/B')))
  assert.notEqual(dataKey(parseRoute('#/tags/rust')), dataKey(parseRoute('#/note/rust')))
  // Refining keeps the same key, so results stay up while new ones load.
  assert.equal(dataKey(parseRoute('#/?q=a')), dataKey(parseRoute('#/?q=ab&tags=x')))
  assert.equal(dataKey(parseRoute('#/graph')), dataKey(parseRoute('#/graph/X?tags=web')))
})
