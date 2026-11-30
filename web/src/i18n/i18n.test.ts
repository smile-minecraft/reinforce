import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { describe, it } from 'node:test'

function load(locale: string): Record<string, unknown> {
  const path = new URL(`./locales/${locale}.json`, import.meta.url)
  return JSON.parse(readFileSync(path, 'utf8')) as Record<string, unknown>
}

function flatten(value: unknown, prefix = ''): Record<string, string> {
  if (typeof value === 'string') return { [prefix]: value }
  if (!value || typeof value !== 'object' || Array.isArray(value)) return {}
  return Object.fromEntries(
    Object.entries(value).flatMap(([key, child]) =>
      Object.entries(flatten(child, prefix ? `${prefix}.${key}` : key)),
    ),
  )
}

function placeholders(value: string): string[] {
  return [...value.matchAll(/{{\s*(\w+)\s*}}/g)].map((match) => match[1]).sort()
}

describe('OAuth translations', () => {
  const en = flatten(load('en'))
  const zhTW = flatten(load('zh-TW'))

  it('has the same OAuth keys in English and Traditional Chinese', () => {
    const enKeys = Object.keys(en).filter((key) => key.startsWith('oauth.')).sort()
    const zhKeys = Object.keys(zhTW).filter((key) => key.startsWith('oauth.')).sort()
    assert.deepEqual(zhKeys, enKeys)
    assert.ok(enKeys.length > 0)
    assert.ok(enKeys.every((key) => en[key].trim().length > 0 && zhTW[key].trim().length > 0))
  })

  it('uses the same interpolation variables in both languages', () => {
    for (const [key, value] of Object.entries(en).filter(([key]) => key.startsWith('oauth.'))) {
      assert.deepEqual(placeholders(zhTW[key]), placeholders(value), key)
    }
  })
})
