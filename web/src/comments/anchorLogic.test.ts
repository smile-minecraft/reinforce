import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import {
  isDetached,
  locateInBlock,
  locateQuote,
  selectorFromSelection,
} from './anchorLogic.ts'

const BLOCK = 'The triple point is the one temperature and pressure where solid, liquid and gas coexist.'

function blocksOf(...texts: string[]) {
  return texts.map((text, index) => ({ block_ref: `b${index}`, text }))
}

describe('selectorFromSelection', () => {
  it('captures the quote with its surrounding context', () => {
    const anchor = selectorFromSelection('triple point', BLOCK, 'card-1:b0')
    assert.equal(anchor.exact, 'triple point')
    assert.equal(anchor.prefix, 'The ')
    assert.ok(anchor.suffix.startsWith(' is the one'))
    assert.equal(anchor.block_ref, 'card-1:b0')
    assert.ok(anchor.block_hint && BLOCK.startsWith(anchor.block_hint))
  })

  it('flattens a multi-line selection before quoting it', () => {
    const anchor = selectorFromSelection('solid,\nliquid', BLOCK, null)
    assert.equal(anchor.exact, 'solid, liquid')
  })
})

describe('locateQuote', () => {
  it('still finds the quote after text is inserted before it in the same paragraph', () => {
    const anchor = selectorFromSelection('triple point', BLOCK, 'b0')
    const edited = `Note: ${BLOCK}`
    const hit = locateQuote(anchor, blocksOf(edited))
    assert.equal(hit.found, true)
    assert.equal(hit.blockRef, 'b0')
    assert.equal(edited.slice(hit.start, hit.end), 'triple point')
  })

  it('finds the quote after a whole new paragraph is inserted ahead of it', () => {
    const anchor = selectorFromSelection('triple point', BLOCK, 'b0')
    const hit = locateQuote(anchor, blocksOf('A brand new opening paragraph.', BLOCK))
    assert.equal(hit.found, true)
    assert.equal(hit.blockRef, 'b1')
    assert.equal(BLOCK.slice(hit.start, hit.end), 'triple point')
  })

  it('uses prefix and suffix to choose between repeated quotes', () => {
    const first = 'The **triple point** is unique.'
    const second = 'A triple point data table follows.'
    const anchor = selectorFromSelection('triple point', first, 'b0')
    const hit = locateQuote(anchor, blocksOf(second, first))
    assert.equal(hit.blockRef, 'b1')
  })

  it('reports the quote as gone once the selected words are deleted', () => {
    const anchor = selectorFromSelection('triple point', BLOCK, 'b0')
    const edited = BLOCK.replace('triple point', 'special case')
    const hit = locateQuote(anchor, blocksOf(edited))
    assert.equal(hit.found, false)
    assert.equal(isDetached(anchor, [edited]), true)
  })

  it('stays attached while the words remain anywhere on the page', () => {
    const anchor = selectorFromSelection('triple point', BLOCK, 'b0')
    assert.equal(isDetached(anchor, ['Nothing here.', BLOCK]), false)
  })
})

describe('locateInBlock', () => {
  it('maps a match back through markdown and extra whitespace', () => {
    const rendered = 'The **triple point**  is\nunique.'
    const hit = locateInBlock({ exact: 'triple point', prefix: 'The **', suffix: ' is unique.' }, rendered)
    assert.ok(hit)
    assert.equal(rendered.slice(hit.start, hit.end), 'triple point')
  })

  it('returns null when the words are gone from the block', () => {
    assert.equal(locateInBlock({ exact: 'missing words', prefix: '', suffix: '' }, BLOCK), null)
  })
})
