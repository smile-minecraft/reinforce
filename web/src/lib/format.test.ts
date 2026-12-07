import { formatDate, formatDateTime } from './format.ts'
import assert from 'node:assert/strict'
import { describe, test } from 'node:test'

describe('lib/format', () => {
  test('renders missing and invalid timestamps as the fallback', () => {
    assert.equal(formatDateTime(null, 'zh-TW'), '—')
    assert.equal(formatDateTime(undefined, 'zh-TW', 'never'), 'never')
    assert.equal(formatDateTime('not-a-date', 'zh-TW'), '—')
    assert.equal(formatDate(null, 'en'), '—')
  })

  test('renders timestamps with Intl in the requested locale', () => {
    const iso = '2026-03-14T09:30:00.000Z'
    const zh = formatDateTime(iso, 'zh-TW')
    const en = formatDateTime(iso, 'en')
    assert.ok(zh.length > 0)
    assert.ok(en.length > 0)
    assert.notEqual(zh, en)
    assert.ok(zh.includes('2026'))
    assert.ok(en.includes('2026'))
  })
})
