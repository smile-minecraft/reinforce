import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import type { KnowledgeCard, Note, OcclusionMask, Pin } from '../api/types.ts'
import {
  addMask,
  addPin,
  buildInlineReviseRequest,
  createMask,
  createPin,
  isEntityDirty,
  moveCardRef,
  removeMask,
  removePin,
  setCardRefs,
  setDiagramSource,
  setImageMetadata,
  setMarkdownText,
  setMaskAt,
  setMathSource,
  setPinAt,
  setSectionHeading,
  setSectionIntro,
} from './inlineEntityModel.ts'
import { parseEditableBlocks, serializeEditableBlocks } from './markdownBlocks.ts'
import { buildRevisePatch } from '../workspace/workbenchModel.ts'

function card(): KnowledgeCard {
  return {
    id: '01a21714-c98d-7b1d-92e4-b2d361f54d7f',
    subject: 'physics',
    topics: ['phase diagram'],
    title: '相位圖上的特徵點',
    blocks: [
      { type: 'markdown', text: '# 標題\n\n第一段 **bold** 與 $x^2$。\n' },
      { type: 'markdown', text: '第二段原文 *italic*。\n' },
      {
        type: 'interactive_pins',
        resource_id: 'img',
        overlay_resource_id: null,
        pins: [
          {
            no: 1,
            x: 0.4,
            y: 0.41,
            label_x: 0.54,
            label_y: 0.25,
            term_primary: '三相點',
            term_secondary: null,
            detail: null,
            hint: null,
            linked_card_id: null,
          },
        ],
      },
      {
        type: 'image_occlusion',
        resource_id: 'img',
        masks: [{ group_id: 'solid', rect: { x: 0.13, y: 0.71, w: 0.11, h: 0.08 } }],
      },
      { type: 'math', latex: 'x^2', display: true },
      { type: 'diagram', source: 'graph TD', syntax: 'mermaid', svg_cache: '<svg/>', node_bindings: [] },
      { type: 'image', resource_id: 'img', alt: 'old', caption: 'old caption' },
    ],
    anchor_ids: [],
    status: 'published',
    verification: 'verified',
    unsure_count: 0,
    metadata: {},
    created_at: '2026-01-01T00:00:00.000000Z',
    updated_at: '2026-01-01T00:00:00.000000Z',
  }
}

function note(): Note {
  return {
    id: '01a21714-c98d-769f-be7a-f92b11e5cc60',
    subject: 'physics',
    title: '相位變化入門',
    outline: [
      {
        type: 'section',
        heading: '讀圖與相變',
        intro_markdown: '從相位圖出發。',
        children: [
          { type: 'card_ref', card_id: 'a' },
          { type: 'card_ref', card_id: 'b' },
        ],
      },
      {
        type: 'section',
        heading: '定量關係',
        intro_markdown: null,
        children: [{ type: 'card_ref', card_id: 'c' }],
      },
    ],
    view_settings: {},
    status: 'published',
    created_at: '2026-01-01T00:00:00.000000Z',
    updated_at: '2026-01-01T00:00:00.000000Z',
  }
}

describe('inline entity model: byte-preserving revisions', () => {
  it('load -> no edit -> save sends exactly the loaded editable data', () => {
    const original = card()
    const request = buildInlineReviseRequest(original, original, false, 'knowledge_card')
    assert.deepStrictEqual(request.data, buildRevisePatch(original))
    const sentBlocks = request.data.blocks as Array<{ text?: string }>
    const first = original.blocks[0]
    assert.equal(sentBlocks[0]?.text, first && 'text' in first ? first.text : '')
    assert.equal(request.expected_updated_at, original.updated_at)
    assert.equal(request.publish_now, false)
    assert.equal(isEntityDirty(original, structuredClone(original)), false)
  })

  it('editing one Markdown block leaves every other block byte-identical', () => {
    const original = card()
    const blocks = parseEditableBlocks('# 標題\n\n新的第一段 **bold** 與 $x^2$。\n')
    const draft = setMarkdownText(original, 0, serializeEditableBlocks(blocks))
    assert.equal(draft.blocks[0]?.type, 'markdown')
    assert.equal(draft.blocks[0]?.text, '# 標題\n\n新的第一段 **bold** 與 $x^2$。\n')
    assert.deepStrictEqual(draft.blocks[1], original.blocks[1])
    assert.deepStrictEqual(draft.blocks.slice(2), original.blocks.slice(2))
    assert.equal(isEntityDirty(original, draft), true)
  })

  it('keeps untouched markdown byte-for-byte even when its source is not canonical', () => {
    const original = card()
    const raw = 'non canonical   spacing\n\n\nnext'
    const withRaw = setMarkdownText(original, 1, raw)
    const draft = setMarkdownText(withRaw, 0, 'changed\n')
    assert.equal(draft.blocks[1]?.type, 'markdown')
    assert.equal(draft.blocks[1]?.text, raw)
  })

  it('builds a revise request without hidden fields', () => {
    const original = card()
    const request = buildInlineReviseRequest(original, original, true, 'knowledge_card')
    assert.equal(Object.hasOwn(request.data, 'id'), false)
    assert.equal(Object.hasOwn(request.data, 'updated_at'), false)
    assert.equal(Object.hasOwn(request.data, 'anchor_ids'), false)
    assert.equal(request.publish_now, true)
  })
})

describe('inline entity model: pins and masks', () => {
  it('updates pin coordinates and terms without changing other pins', () => {
    const original = card()
    const extra: Pin = { ...createPin(original.blocks[2]?.type === 'interactive_pins' ? original.blocks[2].pins : []), no: 2 }
    let draft = addPin(original, 2, extra)
    draft = setPinAt(draft, 2, 1, { x: 0.25, y: 0.6, term_primary: '臨界點' })
    const block = draft.blocks[2]
    assert.equal(block?.type, 'interactive_pins')
    if (block?.type !== 'interactive_pins') return
    assert.deepStrictEqual(block.pins.map((pin) => pin.no), [1, 2])
    assert.equal(block.pins[0]?.x, 0.25)
    assert.equal(block.pins[0]?.term_primary, '臨界點')
    assert.deepStrictEqual(block.pins[1], extra)
    draft = removePin(draft, 2, 2)
    const after = draft.blocks[2]
    assert.equal(after?.type, 'interactive_pins')
    if (after?.type === 'interactive_pins') assert.equal(after.pins.length, 1)
  })

  it('moves, resizes, adds and deletes occlusion masks', () => {
    const original = card()
    const first = original.blocks[3]
    assert.equal(first?.type, 'image_occlusion')
    if (first?.type !== 'image_occlusion') return
    const moved: OcclusionMask = {
      group_id: 'liquid',
      rect: { x: 0.5, y: 0.7, w: 0.15, h: 0.09 },
    }
    let draft = setMaskAt(original, 3, 0, moved)
    draft = addMask(draft, 3, createMask('vapor'))
    const withMask = draft.blocks[3]
    assert.equal(withMask?.type, 'image_occlusion')
    if (withMask?.type === 'image_occlusion') {
      assert.equal(withMask.masks.length, 2)
      assert.deepStrictEqual(withMask.masks[0], moved)
      assert.deepStrictEqual(withMask.masks[1]?.group_id, 'vapor')
    }
    draft = removeMask(draft, 3, 1)
    const after = draft.blocks[3]
    assert.equal(after?.type, 'image_occlusion')
    if (after?.type === 'image_occlusion') assert.equal(after.masks.length, 1)
  })

  it('edits math, diagram and image metadata without losing sibling blocks', () => {
    const original = card()
    let draft = setMathSource(original, 4, '\\frac{a}{b}', false)
    draft = setDiagramSource(draft, 5, 'graph LR')
    draft = setImageMetadata(draft, 6, 'new caption', 'new alt')
    const math = draft.blocks[4]
    const diagram = draft.blocks[5]
    const image = draft.blocks[6]
    assert.deepStrictEqual(math, { type: 'math', latex: '\\frac{a}{b}', display: false })
    assert.equal(diagram?.type, 'diagram')
    if (diagram?.type === 'diagram') {
      assert.equal(diagram.source, 'graph LR')
      assert.equal(diagram.svg_cache, null)
    }
    assert.deepStrictEqual(image, { type: 'image', resource_id: 'img', alt: 'new alt', caption: 'new caption' })
    assert.deepStrictEqual(draft.blocks.slice(0, 4), original.blocks.slice(0, 4))
  })
})

describe('inline entity model: notes', () => {
  it('edits section headings and intros in place', () => {
    const original = note()
    let draft = setSectionHeading(original, [0], '新的章節')
    draft = setSectionIntro(draft, [0], '新的導言 **bold**。')
    assert.equal(draft.outline[0]?.type, 'section')
    if (draft.outline[0]?.type === 'section') {
      assert.equal(draft.outline[0].heading, '新的章節')
      assert.equal(draft.outline[0].intro_markdown, '新的導言 **bold**。')
    }
    assert.deepStrictEqual(draft.outline[1], original.outline[1])
  })

  it('adds, removes and reorders knowledge point references', () => {
    const original = note()
    let draft = setCardRefs(original, [0], ['a', 'b', 'c'])
    draft = moveCardRef(draft, [0], 'c', -1)
    const section = draft.outline[0]
    assert.equal(section?.type, 'section')
    if (section?.type === 'section') {
      assert.deepStrictEqual(
        section.children.filter((child) => child.type === 'card_ref').map((child) => child.card_id),
        ['a', 'c', 'b'],
      )
    }
    draft = setCardRefs(draft, [0], ['a', 'b'])
    const after = draft.outline[0]
    assert.equal(after?.type, 'section')
    if (after?.type === 'section') assert.equal(after.children.length, 2)
    assert.deepStrictEqual(draft.outline[1], original.outline[1])
  })

  it('detects a note draft change', () => {
    const original = note()
    assert.equal(isEntityDirty(original, structuredClone(original)), false)
    assert.equal(isEntityDirty(original, setSectionHeading(original, [1], 'changed')), true)
  })
})
