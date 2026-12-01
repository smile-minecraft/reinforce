import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { describe, it } from 'node:test'

function load(locale: string): Record<string, unknown> {
  const path = new URL(`../i18n/locales/${locale}.json`, import.meta.url)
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

const EDITOR_KEYS = [
  'editor.editButton',
  'editor.blockMode',
  'editor.textMode',
  'editor.moveUp',
  'editor.moveDown',
  'editor.deleteBlock',
  'editor.empty',
  'editor.publishNow',
  'editor.saveRevision',
  'editor.savedStaged',
  'editor.savedPublished',
  'editor.conflictError',
  'editor.validationErrors',
  'editor.invalidKind',
  'editor.examSourceKind',
  'editor.examYear',
  'editor.expectedQuestions',
  'editor.linkedCardsKept',
  'editor.pinsStaged',
  'editor.targets.paragraph',
  'editor.targets.heading',
  'editor.targets.callout',
  'editor.targets.list',
  'editor.targets.table',
  'editor.targets.code',
  'editor.targets.quote',
  'editor.targets.rule',
  'editor.fields.headingLevel',
  'editor.fields.text',
  'editor.fields.calloutKind',
  'editor.fields.fold',
  'editor.fields.title',
  'editor.fields.body',
  'editor.fields.language',
  'editor.fields.code',
  'editor.fields.ordered',
  'editor.fields.start',
  'editor.fields.items',
  'editor.fields.removeItem',
  'editor.fields.addItem',
  'editor.fields.headers',
  'editor.fields.rows',
  'editor.fields.addRow',
  'editor.fields.addColumn',
  'editor.fields.removeRow',
  'editor.fields.rawMarkdown',
  'editor.fold.none',
  'editor.fold.open',
  'editor.fold.closed',
  'workspace.workbench.list',
  'workspace.workbench.cards',
  'workspace.workbench.questions',
  'workspace.workbench.openList',
  'workspace.workbench.empty',
  'triage.filterTitle',
  'triage.filterAll',
  'triage.noTypeMatches',
  'triage.answerSourceKind',
]

describe('workbench translations', () => {
  const en = flatten(load('en'))
  const zhTW = flatten(load('zh-TW'))

  it('keeps every editor and workbench key in both locales', () => {
    for (const key of EDITOR_KEYS) {
      assert.ok(en[key]?.trim(), `missing en: ${key}`)
      assert.ok(zhTW[key]?.trim(), `missing zh-TW: ${key}`)
    }
  })

  it('uses the same interpolation variables in both locales', () => {
    const placeholders = (value: string) =>
      [...value.matchAll(/{{\s*(\w+)\s*}}/g)].map((match) => match[1]).sort()
    for (const key of EDITOR_KEYS) {
      assert.deepEqual(placeholders(zhTW[key]), placeholders(en[key]), key)
    }
  })
})
