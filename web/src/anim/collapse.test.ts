import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { describe, it } from 'node:test'
import { isCardCollapsed, isChapterCollapsed } from './collapse.ts'

const sourceDir = join(import.meta.dirname, '..')
const css = readFileSync(join(sourceDir, 'index.css'), 'utf8')
const notePage = readFileSync(join(sourceDir, 'pages', 'NotePage.tsx'), 'utf8')

/** Returns the declaration block of the first rule whose selector matches `selector`. */
function ruleBody(sheet: string, selector: string): string {
  const start = sheet.indexOf(selector)
  assert.notEqual(start, -1, `index.css is missing the rule for ${selector}`)
  const open = sheet.indexOf('{', start)
  const close = sheet.indexOf('}', open)
  assert.ok(open !== -1 && close !== -1, `index.css rule ${selector} is not closed`)
  return sheet.slice(open + 1, close)
}

function milliseconds(value: string): number {
  const match = /(-?[\d.]+)ms/.exec(value)
  assert.ok(match, `expected a millisecond duration in "${value}"`)
  return Number.parseFloat(match[1])
}

describe('collapse state transitions', () => {
  it('collapses a card as soon as it is checked', () => {
    assert.equal(isCardCollapsed(false, false), false)
    assert.equal(isCardCollapsed(true, false), true)
  })

  it('expands checked cards again while "show checked" is on', () => {
    assert.equal(isCardCollapsed(true, true), false)
    assert.equal(isCardCollapsed(false, true), false)
    // Turning the toggle back off collapses the still-checked card again.
    assert.equal(isCardCollapsed(true, false), true)
  })

  it('collapses a chapter only when every card in it is hidden', () => {
    assert.equal(isChapterCollapsed(3, 0, false), true)
    assert.equal(isChapterCollapsed(3, 1, false), false)
    assert.equal(isChapterCollapsed(0, 0, false), false)
    assert.equal(isChapterCollapsed(3, 0, true), false)
  })
})

describe('collapse CSS contract', () => {
  it('animates the collapsed grid row, opacity, transform and margin', () => {
    const transition = ruleBody(css, '.rf-collapse-item {')
    assert.match(transition, /grid-template-rows 340ms/)
    assert.match(transition, /opacity 240ms/)
    assert.match(transition, /transform 300ms/)
    assert.match(transition, /margin-bottom 340ms/)
    assert.match(transition, /cubic-bezier\(0\.22, 1, 0\.36, 1\)/)
  })

  it('drives the collapsed state from data-collapsed', () => {
    const collapsed = ruleBody(css, ".rf-collapse-item[data-collapsed='true']")
    assert.match(collapsed, /grid-template-rows:\s*0fr/)
    assert.match(collapsed, /opacity:\s*0/)
    assert.match(collapsed, /pointer-events:\s*none/)
  })

  it('clips the collapsing content instead of letting it overflow', () => {
    const inner = ruleBody(css, '.rf-collapse-item > .rf-collapse-inner')
    assert.match(inner, /overflow:\s*hidden/)
    assert.match(inner, /min-height:\s*0/)
  })

  it('collapses almost instantly when the system asks for reduced motion', () => {
    const reduced = ruleBody(css, '@media (prefers-reduced-motion: reduce)')
    assert.match(reduced, /transition-duration:\s*0\.01ms\s*!important/)
    assert.match(reduced, /animation-duration:\s*0\.01ms\s*!important/)

    const base = milliseconds(ruleBody(css, '.rf-collapse-item {'))
    const reducedMs = milliseconds(/transition-duration:\s*([\d.]+ms)/.exec(reduced)![1])
    assert.ok(reducedMs < base, `reduced motion (${reducedMs}ms) must be shorter than ${base}ms`)
  })

  it('only uses collapse classes that index.css defines', () => {
    const used = new Set(notePage.match(/rf-collapse-[a-z-]+/g))
    assert.ok(used.size > 0, 'NotePage no longer uses any collapse class')
    for (const className of used) {
      assert.ok(css.includes(`.${className}`), `${className} is used but not styled`)
    }
  })
})
