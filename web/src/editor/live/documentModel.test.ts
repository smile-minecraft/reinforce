import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import type { ContentBlock, OutlineNode } from '../../api/types.ts'
import {
  blocksToMarkdown,
  markdownToBlocks,
  markdownToOutline,
  outlineCardIds,
  outlineToMarkdown,
  scanDocument,
} from './documentModel.ts'

const CARD_BLOCKS: ContentBlock[] = [
  {
    type: 'markdown',
    text: '# Phase rule\n\nThe **Gibbs** phase rule:\n\n- one\n- two\n\n| a | b |\n| - | - |\n| 1 | 2 |',
  },
  { type: 'math', latex: 'F = C - P + 2', display: true },
  { type: 'math', latex: 'P', display: false },
  {
    type: 'diagram',
    syntax: 'mermaid',
    source: 'graph TD\n  A-->B',
    svg_cache: null,
    node_bindings: [],
  },
  { type: 'image', resource_id: 'res-1', alt: 'Phase diagram', caption: 'Water "ice" phases' },
  {
    type: 'image_occlusion',
    resource_id: 'res-2',
    masks: [{ group_id: 'g1', rect: { x: 0.1, y: 0.2, w: 0.3, h: 0.1 } }],
  },
  {
    type: 'interactive_pins',
    resource_id: 'res-3',
    overlay_resource_id: null,
    pins: [
      {
        no: 1,
        x: 0.5,
        y: 0.5,
        label_x: 0.6,
        label_y: 0.4,
        term_primary: 'Triple point',
        term_secondary: null,
        detail: null,
        hint: null,
        linked_card_id: null,
      },
    ],
  },
  { type: 'markdown', text: 'Closing words with `code ``` inside`.' },
]

describe('knowledge card Markdown round trip', () => {
  it('turns blocks into Markdown and back without losing anything', () => {
    const markdown = blocksToMarkdown(CARD_BLOCKS)
    const { blocks, issues } = markdownToBlocks(markdown, CARD_BLOCKS)
    assert.deepEqual(issues, [])
    assert.deepEqual(blocks, CARD_BLOCKS)
  })

  it('is stable: saving the reloaded Markdown writes the same text', () => {
    const markdown = blocksToMarkdown(CARD_BLOCKS)
    const again = blocksToMarkdown(markdownToBlocks(markdown).blocks)
    assert.equal(again, markdown)
  })

  it('keeps headings, lists and tables inside the markdown block', () => {
    const { blocks } = markdownToBlocks('## Title\n\n1. a\n2. b\n\n| x |\n| - |\n| 1 |')
    assert.equal(blocks.length, 1)
    assert.equal(blocks[0].type, 'markdown')
  })

  it('keeps a diagram cache only while its source is unchanged', () => {
    const previous: ContentBlock[] = [
      {
        type: 'diagram',
        syntax: 'mermaid',
        source: 'graph TD\n  A-->B',
        svg_cache: '<svg/>',
        node_bindings: [{ node_id: 'A', card_id: 'c1' }],
      },
    ]
    const same = markdownToBlocks('```mermaid\ngraph TD\n  A-->B\n```', previous).blocks[0]
    assert.deepEqual(same, previous[0])
    const edited = markdownToBlocks('```mermaid\ngraph TD\n  A-->C\n```', previous).blocks[0]
    assert.equal(edited.type === 'diagram' && edited.svg_cache, null)
    assert.deepEqual(edited.type === 'diagram' && edited.node_bindings, [
      { node_id: 'A', card_id: 'c1' },
    ])
  })

  it('reports a broken structured block instead of dropping it', () => {
    const { blocks, issues } = markdownToBlocks('```reinforce-pins\n{ not json\n```')
    assert.equal(issues[0].code, 'invalid_structured')
    assert.equal(blocks[0].type, 'markdown')
  })

  it('treats an unclosed fence as text that is still being typed', () => {
    const { blocks } = markdownToBlocks('```mermaid\ngraph TD')
    assert.deepEqual(blocks, [{ type: 'markdown', text: '```mermaid\ngraph TD' }])
  })

  it('keeps ordinary code fences and remote images as Markdown', () => {
    const { blocks } = markdownToBlocks('```js\nlet a = 1\n```\n\n![x](https://example.com/a.png)')
    assert.deepEqual(blocks, [
      { type: 'markdown', text: '```js\nlet a = 1\n```\n\n![x](https://example.com/a.png)' },
    ])
  })
})

const OUTLINE: OutlineNode[] = [
  {
    type: 'section',
    heading: 'Reading the diagram',
    intro_markdown: 'Start from the axes.\n\n$$\nP = \\rho g h\n$$',
    children: [
      { type: 'card_ref', card_id: 'c1' },
      {
        type: 'section',
        heading: 'Boundaries',
        intro_markdown: null,
        children: [{ type: 'card_ref', card_id: 'c2' }],
      },
    ],
  },
  { type: 'section', heading: 'Numbers', intro_markdown: '| a | b |\n| - | - |', children: [] },
]

const TITLES: Record<string, string> = { c1: 'Triple point', c2: 'Critical point' }
const target = (id: string) => TITLES[id] ?? id
const resolve = (name: string) =>
  Object.entries(TITLES).find(([, title]) => title === name)?.[0] ?? (TITLES[name] ? name : null)

describe('note outline Markdown round trip', () => {
  it('writes sections as headings and cards as embeds', () => {
    const markdown = outlineToMarkdown(OUTLINE, target)
    assert.match(markdown, /^# Reading the diagram$/m)
    assert.match(markdown, /^## Boundaries$/m)
    assert.match(markdown, /^!\[\[Triple point\]\]$/m)
  })

  it('reads the Markdown back into the same outline', () => {
    const { outline, issues } = markdownToOutline(outlineToMarkdown(OUTLINE, target), resolve)
    assert.deepEqual(issues, [])
    assert.deepEqual(outline, OUTLINE)
    assert.deepEqual(outlineCardIds(outline), ['c1', 'c2'])
  })

  it('accepts embeds at the top level', () => {
    const { outline } = markdownToOutline('![[Triple point]]', resolve)
    assert.deepEqual(outline, [{ type: 'card_ref', card_id: 'c1' }])
  })

  it('reports embeds it cannot resolve and text it cannot place', () => {
    const { issues } = markdownToOutline(
      'Loose text\n\n# A\n\n![[Nope]]\n\n# B\n\n![[Triple point]]\n\nafter',
      resolve,
    )
    assert.deepEqual(
      issues.map((issue) => issue.code),
      ['text_outside_section', 'unresolved_embed', 'text_after_embed'],
    )
  })
})

describe('scanDocument', () => {
  it('locates structured segments by line for the live preview', () => {
    const segments = scanDocument('# H\n\ntext\n\n$$\nx\n$$\n\n![[Card]]', { headings: true })
    assert.deepEqual(
      segments.map((s) => [s.kind, s.startLine, s.endLine]),
      [
        ['heading', 0, 0],
        ['text', 1, 3],
        ['math', 4, 6],
        ['text', 7, 7],
        ['embed', 8, 8],
      ],
    )
  })
})
