import { formatDate, formatDateTimeFull } from './format.ts'
import assert from 'node:assert/strict'
import { describe, test } from 'node:test'

describe('lib/format', () => {
  test('renders missing and invalid timestamps as the fallback', () => {
    assert.equal(formatDateTimeFull(null, 'zh-TW'), '-')
    assert.equal(formatDateTimeFull(undefined, 'zh-TW', 'never'), 'never')
    assert.equal(formatDateTimeFull('not-a-date', 'zh-TW', '—'), '—')
    assert.equal(formatDate(null, 'en'), '—')
  })

  test('renders timestamps with Intl in the requested locale', () => {
    const iso = '2026-03-14T09:30:00.000Z'
    const zh = formatDateTimeFull(iso, 'zh-TW')
    const en = formatDateTimeFull(iso, 'en')
    assert.ok(zh.length > 0)
    assert.ok(en.length > 0)
    assert.notEqual(zh, en)
    assert.ok(zh.includes('2026'))
    assert.ok(en.includes('2026'))
  })
})
