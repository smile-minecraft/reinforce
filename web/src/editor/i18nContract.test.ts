import assert from 'node:assert/strict'
import { readdirSync, readFileSync } from 'node:fs'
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
  'editor.inline.badge',
  'editor.inline.editButton',
  'editor.inline.done',
  'editor.inline.discard',
  'editor.inline.unsaved',
  'editor.inline.leaveConfirm',
  'editor.inline.conflictTitle',
  'editor.inline.conflictBody',
  'editor.inline.reload',
  'editor.inline.save',
  'editor.inline.saveHint',
  'editor.inline.insert',
  'editor.inline.add',
  'editor.inline.blockType',
  'editor.inline.bold',
  'editor.inline.italic',
  'editor.inline.link',
  'editor.inline.linkPrompt',
  'editor.inline.moveUp',
  'editor.inline.moveDown',
  'editor.inline.delete',
  'editor.inline.empty',
  'editor.inline.editSource',
  'editor.inline.preview',
  'editor.inline.latex',
  'editor.inline.displayMath',
  'editor.inline.diagramSource',
  'editor.inline.syntax',
  'editor.inline.caption',
  'editor.inline.alt',
  'editor.inline.pinAdd',
  'editor.inline.pinDelete',
  'editor.inline.pinTerm',
  'editor.inline.pinSecondary',
  'editor.inline.pinDetail',
  'editor.inline.maskAdd',
  'editor.inline.maskDelete',
  'editor.inline.maskGroup',
  'editor.inline.maskX',
  'editor.inline.maskY',
  'editor.inline.maskW',
  'editor.inline.maskH',
  'editor.inline.maskResize',
  'editor.inline.blockEdit',
  'editor.inline.blockDone',
  'editor.inline.partEdit',
  'editor.inline.emptyBlock',
  'editor.inline.sectionMoveUp',
  'editor.inline.sectionMoveDown',
  'editor.inline.sectionHeading',
  'editor.inline.sectionIntro',
  'editor.inline.sectionAdd',
  'editor.inline.sectionDelete',
  'editor.inline.cardRefs',
  'editor.inline.cardRefAdd',
  'editor.inline.cardRefDelete',
  'editor.inline.chooseCard',
  'editor.inline.noCards',
  'editor.inline.title',
  'editor.inline.saved',
  'editor.inline.math',
  'editor.inline.diagram',
  'editor.inline.image',
  'editor.inline.pins',
  'editor.inline.occlusion',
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

function sourceFiles(dir: URL): string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const child = new URL(`${entry.name}${entry.isDirectory() ? '/' : ''}`, dir)
    if (entry.isDirectory()) return sourceFiles(child)
    return /\.tsx?$/.test(entry.name) && !/\.test\.tsx?$/.test(entry.name) ? [child.pathname] : []
  })
}

/** Literal `t('key')` calls; template keys are dynamic and stay out of the contract. */
function literalTranslationKeys(source: string): string[] {
  return [...source.matchAll(/\bt\(\s*'([a-zA-Z0-9_.]+)'/g)].map((match) => match[1])
}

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

  it('keeps every literal t() key in both locales', () => {
    const missing: string[] = []
    for (const file of sourceFiles(new URL('../', import.meta.url))) {
      for (const key of literalTranslationKeys(readFileSync(file, 'utf8'))) {
        const present = (messages: Record<string, string>) =>
          Boolean(
            messages[key]?.trim() ??
              messages[`${key}_other`]?.trim() ??
              messages[`${key}_one`]?.trim(),
          )
        if (!present(en)) missing.push(`en: ${key} (${file})`)
        if (!present(zhTW)) missing.push(`zh-TW: ${key} (${file})`)
      }
    }
    assert.deepEqual(missing, [])
  })
})
