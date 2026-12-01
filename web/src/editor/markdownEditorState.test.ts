import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import type { ContentBlock } from '../api/types'
import { parseEditableBlocks, serializeEditableBlocks } from './markdownBlocks.ts'
import {
  applyBlockAction,
  buildRevisePatch,
  replaceMarkdownBlockText,
  updateContentBlockText,
} from './markdownEditorState.ts'

interface CardDraft {
  id: string
  anchor_ids: string[]
  blocks: ContentBlock[]
}

describe('markdownEditorState: block state', () => {
  it('round-trips every supported editable block shape', () => {
    const markdown = [
      '# Heading',
      '',
      'A paragraph with **inline** text.',
      '',
      '- first',
      '- second',
      '',
      '| Left | Right |',
      '| --- | --- |',
      '| a | b |',
      '',
      '> [!tip] Remember',
      '> Body line',
      '',
      '```ts',
      'const x = 1',
      '```',
    ].join('\n')

    const blocks = parseEditableBlocks(markdown)
    assert.deepEqual(
      blocks.map((block) => block.type),
      ['heading', 'paragraph', 'list', 'table', 'callout', 'code'],
    )
    assert.equal(serializeEditableBlocks(blocks), `${markdown}\n`)
  })

  it('applies toolbar actions with a usable active block', () => {
    const blocks = parseEditableBlocks('One\n\nTwo')
    const converted = applyBlockAction(blocks, 0, { type: 'convert', target: 'heading' })
    assert.equal(converted.blocks[0].type, 'heading')
    assert.equal(converted.activeIndex, 0)

    const added = applyBlockAction(converted.blocks, 0, { type: 'add', target: 'callout' })
    assert.equal(added.blocks.length, 3)
    assert.equal(added.blocks[1].type, 'callout')
    assert.equal(added.activeIndex, 1)

    const moved = applyBlockAction(added.blocks, 1, { type: 'move', delta: -1 })
    assert.equal(moved.blocks[0].type, 'callout')
    assert.equal(moved.activeIndex, 0)

    const removed = applyBlockAction(moved.blocks, 0, { type: 'delete' })
    assert.equal(removed.blocks.length, 2)
    assert.equal(removed.activeIndex, 0)
  })

  it('updates one markdown content block without touching hidden fields', () => {
    const original: CardDraft = {
      id: 'c1',
      anchor_ids: ['a1'],
      blocks: [
        { type: 'markdown', text: 'Old' },
        { type: 'interactive_pins', resource_id: 'r1', overlay_resource_id: null, pins: [] },
      ],
    }

    const next = updateContentBlockText(
      original as unknown as Record<string, unknown>,
      'blocks',
      0,
      'New',
    ) as unknown as CardDraft

    assert.equal(next.anchor_ids, original.anchor_ids)
    assert.equal(next.id, 'c1')
    assert.deepEqual(next.blocks[0], { type: 'markdown', text: 'New' })
    assert.deepEqual(next.blocks[1], original.blocks[1])
  })

  it('uses serialize/parse when replacing markdown text', () => {
    const original = '# Heading\n\nOld'
    const next = replaceMarkdownBlockText(original, '# Heading\n\nNew')
    assert.equal(next, '# Heading\n\nNew')
  })

  it('inserts at index 0 with activeIndex 0 when adding to empty blocks', () => {
    const afterEmpty = applyBlockAction([], 0, { type: 'add', target: 'paragraph' })
    assert.equal(afterEmpty.blocks.length, 1)
    assert.equal(afterEmpty.blocks[0].type, 'paragraph')
    assert.equal(afterEmpty.activeIndex, 0)

    const beforeEmpty = applyBlockAction([], 0, {
      type: 'add',
      target: 'heading',
      position: 'before',
    })
    assert.equal(beforeEmpty.blocks.length, 1)
    assert.equal(beforeEmpty.blocks[0].type, 'heading')
    assert.equal(beforeEmpty.activeIndex, 0)
  })

  it('drops frozen fields from a published entity revision', () => {
    const patch = buildRevisePatch({
      id: 'q1',
      anchor_ids: ['a1'],
      verification: 'verified',
      unsure_count: 2,
      created_at: '2026-01-01T00:00:00Z',
      updated_at: '2026-01-02T00:00:00Z',
      stem_blocks: [{ type: 'markdown', text: 'Stem' }],
    })

    assert.deepEqual(patch, { stem_blocks: [{ type: 'markdown', text: 'Stem' }] })
  })
})
