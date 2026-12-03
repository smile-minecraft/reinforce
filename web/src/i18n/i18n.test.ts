import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { describe, it } from 'node:test'
import i18next from 'i18next'

/**
 * The plural suffixes i18next asks for. English has an `one` and an `other`
 * category, Traditional Chinese only has `other` (see the test below, which
 * pins that assumption to `Intl.PluralRules`).
 */
const PLURAL_SUFFIXES = ['one', 'other'] as const
const COUNT_PLACEHOLDER = /\{\{\s*count\s*\}\}/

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

function isPluralForm(key: string): boolean {
  return PLURAL_SUFFIXES.some((suffix) => key.endsWith(`_${suffix}`))
}

/** Base keys that interpolate `{{count}}`, in other words the messages that need plural forms. */
function countKeys(messages: Record<string, string>): string[] {
  return Object.keys(messages)
    .filter((key) => !isPluralForm(key) && COUNT_PLACEHOLDER.test(messages[key]))
    .sort()
}

function sample(name: string, count: number): string | number {
  return name === 'count' ? count : name.toUpperCase()
}

function render(template: string, count: number): string {
  return template.replace(/\{\{\s*(\w+)\s*\}\}/g, (_match, name: string) =>
    String(sample(name, count)),
  )
}

function sampleValues(template: string, count: number): Record<string, string | number> {
  return Object.fromEntries(placeholders(template).map((name) => [name, sample(name, count)]))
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

describe('count plurals', () => {
  const en = flatten(load('en'))
  const zhTW = flatten(load('zh-TW'))
  const bases = countKeys(en)

  it('finds the countable messages', () => {
    assert.ok(bases.length > 0, 'expected messages that interpolate count')
  })

  it('gives every English count message an _one and an _other form', () => {
    for (const base of bases) {
      const one = en[`${base}_one`]
      const other = en[`${base}_other`]
      assert.ok(one?.trim(), `missing en: ${base}_one`)
      assert.ok(other?.trim(), `missing en: ${base}_other`)
      assert.deepEqual(placeholders(one), placeholders(other), `en: ${base} forms`)
      assert.ok(placeholders(one).includes('count'), `en: ${base} forms must interpolate count`)
      for (const value of [en[base], one, other]) {
        assert.ok(!value.includes('(s)'), `en: ${base} still uses the "(s)" workaround`)
      }
    }
  })

  it('needs only the _other form in Traditional Chinese', () => {
    assert.deepEqual(new Intl.PluralRules('zh-TW').resolvedOptions().pluralCategories, ['other'])
    for (const base of bases) {
      const other = zhTW[`${base}_other`]
      assert.ok(other?.trim(), `missing zh-TW: ${base}_other`)
      assert.deepEqual(placeholders(other), placeholders(en[`${base}_other`]), `zh-TW: ${base}_other`)
      assert.equal(zhTW[`${base}_one`], undefined, `zh-TW needs no singular form: ${base}_one`)
    }
  })

  it('renders singular counts as singular in English and as the only form in Chinese', async () => {
    const enI18n = i18next.createInstance()
    await enI18n.init({ resources: { en: { translation: en } }, lng: 'en' })
    const zhI18n = i18next.createInstance()
    await zhI18n.init({
      resources: { 'zh-TW': { translation: zhTW } },
      lng: 'zh-TW',
    })
    for (const base of bases) {
      for (const count of [0, 1, 2]) {
        const suffix = count === 1 ? 'one' : 'other'
        assert.equal(
          enI18n.t(base, sampleValues(en[`${base}_${suffix}`], count)),
          render(en[`${base}_${suffix}`], count),
          `en ${base} with count ${count}`,
        )
        assert.equal(
          zhI18n.t(base, sampleValues(zhTW[`${base}_other`], count)),
          render(zhTW[`${base}_other`], count),
          `zh-TW ${base} with count ${count}`,
        )
      }
    }
  })
})
