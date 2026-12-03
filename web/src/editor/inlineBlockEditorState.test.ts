import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import { parseEditableBlocks, serializeEditableBlocks } from './markdownBlocks.ts'
import {
  activated,
  addListItem,
  deactivateBlock,
  editBlockText,
  insertMarkdownLink,
  isComposingKey,
  markdownFromState,
  removeListItem,
  runBlockAction,
  selectBlock,
  shouldCreateBlockOnEnter,
  stateFromMarkdown,
  wrapInlineSelection,
} from './inlineBlockEditorState.ts'

// Copied verbatim from the round-trip fixtures in markdownBlocks.test.ts.
const fixtures = [
  '# Title\n\nBody with **bold**, *italic*, `code`, $x^2$ and [link](url).',
  '---\n\n***\n\n___',
  '```ts\nconst x = 1\n```\n\n~~~\nplain ~ line\n~~~',
  '- first\n  continued **bold**\n* second\n+ third\n\n3. alpha\n  continued $x$\n4. beta',
  '| 語言 | 表達式 |\n| :--- | ---: |\n| **TS** | `a \\| b` |\n| C++ | $x^2$ |',
  '> [!tip]+ 小提示\n> 第一行 **bold**\n>\n> 第三行 `code`\n\n> [!warning]- 注意\n> 內容\n\n> [!note] 一般\n> 內文',
  '> quoted line\n>\n> [link](url)',
  '',
]

const mixedDocument = [
  '# Study guide',
  '',
  'Intro paragraph with **bold** and $E = mc^2$.',
  '',
  '| Topic | Note |',
  '| --- | --- |',
  '| phase | `a \\| b` |',
  '',
  '> [!tip]+ Remember',
  '> Read the [diagram](https://example.com).',
  '',
  '2. first',
  '3. second',
  '',
  '```ts',
  'const answer = 42',
  '```',
  '',
  '> Final quote',
  '',
  '---',
].join('\n')

describe('inline block editor: load -> state -> save', () => {
  for (const [index, source] of [...fixtures, mixedDocument].entries()) {
    it(`keeps every byte of the canonical form for fixture ${index + 1}`, () => {
      const baseline = serializeEditableBlocks(parseEditableBlocks(source))
      const state = stateFromMarkdown(source)

      assert.deepStrictEqual(state.blocks, parseEditableBlocks(source))
      assert.equal(markdownFromState(state), baseline)
      assert.equal(serializeEditableBlocks(parseEditableBlocks(markdownFromState(state))), baseline)
      assert.deepStrictEqual(stateFromMarkdown(markdownFromState(state)).blocks, state.blocks)
    })
  }

  it('is byte-identical when the source is already canonical', () => {
    const source = '# Study guide\n\nIntro paragraph with **bold** and $E = mc^2$.\n'
    assert.equal(markdownFromState(stateFromMarkdown(source)), source)
  })

  it('edits one paragraph without touching its neighbours', () => {
    let state = stateFromMarkdown('# Title\n\nOriginal body with **bold**.\n\n- one\n')
    state = selectBlock(state, 1)
    state = editBlockText(state, 'Edited body with `code` and $x^2$.')
    assert.equal(
      markdownFromState(state),
      '# Title\n\nEdited body with `code` and $x^2$.\n\n- one\n',
    )
    state = deactivateBlock(state)
    assert.equal(state.activeIndex, null)
  })

  it('activates the first leaf so the first keystroke is never dropped', () => {
    const loaded = stateFromMarkdown('# Title\n\nBody.\n')
    assert.equal(loaded.activeIndex, null)
    const ready = activated(loaded)
    assert.equal(ready.activeIndex, 0)
    // Without an active leaf every text edit would silently no-op.
    assert.equal(editBlockText(loaded, 'dropped'), loaded)
    assert.equal(markdownFromState(editBlockText(ready, 'Typed')), '# Typed\n\nBody.\n')
    assert.deepEqual(activated(ready), ready)
  })

  it('edits a heading while keeping its level and inline syntax', () => {
    let state = stateFromMarkdown('## Old **heading**\n\nBody.\n')
    state = selectBlock(state, 0)
    state = editBlockText(state, 'New $x^2$ heading')
    assert.equal(markdownFromState(state), '## New $x^2$ heading\n\nBody.\n')
  })

  it('edits a list item and reuses the shared reducer for add/remove', () => {
    let state = stateFromMarkdown('3. alpha\n4. beta\n\nlast paragraph\n')
    state = selectBlock(state, 0)
    state = editBlockText(state, 'alpha $x^2$', 0)
    assert.equal(markdownFromState(state), '3. alpha $x^2$\n4. beta\n\nlast paragraph\n')

    state = addListItem(state)
    assert.equal(markdownFromState(state), '3. alpha $x^2$\n4. beta\n5. \n\nlast paragraph\n')
    state = removeListItem(state, 2)
    assert.equal(markdownFromState(state), '3. alpha $x^2$\n4. beta\n\nlast paragraph\n')
  })

  it('adds, moves and deletes blocks through the shared reducer', () => {
    let state = stateFromMarkdown('one\n\ntwo\n')
    state = selectBlock(state, 0)
    state = runBlockAction(state, { type: 'add', target: 'paragraph' })
    // An empty block serializes to nothing, so the neighbour stays byte-identical.
    assert.equal(markdownFromState(state), 'one\n\ntwo\n')
    state = runBlockAction(state, { type: 'convert', target: 'heading' })
    assert.equal(markdownFromState(state), 'one\n\n## \n\ntwo\n')
    state = runBlockAction(state, { type: 'move', delta: 1 })
    assert.equal(markdownFromState(state), 'one\n\ntwo\n\n## \n')
    state = runBlockAction(state, { type: 'delete' })
    assert.equal(markdownFromState(state), 'one\n\ntwo\n')
  })
})

describe('inline block editor: Enter and IME', () => {
  it('ignores Enter while IME is composing', () => {
    assert.equal(isComposingKey({ key: 'Enter', isComposing: true }), true)
    assert.equal(isComposingKey({ key: 'Enter', keyCode: 229 }), true)
    assert.equal(isComposingKey({ key: 'Process', isComposing: true }), true)
    assert.equal(shouldCreateBlockOnEnter({ key: 'Enter', keyCode: 229, isComposing: true }), false)
    assert.equal(shouldCreateBlockOnEnter({ key: 'Enter', shiftKey: true }), false)
  })

  it('accepts a plain Enter and a non-IME key', () => {
    assert.equal(shouldCreateBlockOnEnter({ key: 'Enter' }), true)
    assert.equal(shouldCreateBlockOnEnter({ key: 'Enter', keyCode: 13 }), true)
    assert.equal(isComposingKey({ key: 'a' }), false)
  })
})

describe('inline block editor: inline formatting', () => {
  it('wraps a selection with bold markers', () => {
    const result = wrapInlineSelection('hello world', 6, 11, '**', '**', 'text')
    assert.deepStrictEqual(result, { text: 'hello **world**', start: 8, end: 13 })
    assert.equal(result.text.slice(result.start, result.end), 'world')
  })

  it('inserts a placeholder with italic markers when nothing is selected', () => {
    const result = wrapInlineSelection('', 0, 0, '*', '*', 'text')
    assert.deepStrictEqual(result, { text: '*text*', start: 1, end: 5 })
  })

  it('inserts a link and selects the URL', () => {
    const result = insertMarkdownLink('see notes', 4, 9)
    assert.equal(result.text, 'see [notes](url)')
    assert.equal(result.text.slice(result.start, result.end), 'url')
  })
})
