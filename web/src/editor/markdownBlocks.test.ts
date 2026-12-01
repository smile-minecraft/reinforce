import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import {
  parseEditableBlocks,
  serializeEditableBlocks,
  type EditableMarkdownBlock,
} from './markdownBlocks.ts'

describe('parseEditableBlocks', () => {
  it('parses headings, paragraphs, rules and quotes while keeping inline syntax', () => {
    const inline =
      'Use **bold**, *italic*, `code`, $x^2$ and [link](https://example.com) inline.'
    const src = [
      '# First',
      '',
      '## Second with **bold**',
      '',
      inline,
      '',
      '---',
      '',
      '***',
      '',
      '> quoted line',
      '> [link](url)',
    ].join('\n')

    assert.deepStrictEqual(parseEditableBlocks(src), [
      { type: 'heading', level: 1, text: 'First' },
      { type: 'heading', level: 2, text: 'Second with **bold**' },
      { type: 'paragraph', text: inline },
      { type: 'rule' },
      { type: 'rule' },
      { type: 'quote', text: 'quoted line\n[link](url)' },
    ])
  })

  it('parses every heading level and rule variant', () => {
    const src = ['# One', '## Two', '### Three', '#### Four', '##### Five', '###### Six', '___'].join(
      '\n',
    )
    const blocks = parseEditableBlocks(src)

    assert.deepStrictEqual(
      blocks.map((block) => (block.type === 'heading' ? block.level : block.type)),
      [1, 2, 3, 4, 5, 6, 'rule'],
    )
    assert.deepStrictEqual(parseEditableBlocks('***'), [{ type: 'rule' }])
  })

  it('parses fenced code with and without a language', () => {
    const src = ['```ts', 'const x = 1', '```', '', '~~~', 'plain ~ line', '~~~'].join('\n')

    assert.deepStrictEqual(parseEditableBlocks(src), [
      { type: 'code', language: 'ts', code: 'const x = 1' },
      { type: 'code', language: null, code: 'plain ~ line' },
    ])
  })

  it('parses bullet and ordered lists, preserving the start number and continuations', () => {
    const src = [
      '- first',
      '  continued **bold**',
      '* second',
      '+ third',
      '',
      '3. alpha',
      '  continued $x$',
      '4. beta',
    ].join('\n')

    assert.deepStrictEqual(parseEditableBlocks(src), [
      {
        type: 'list',
        ordered: false,
        start: 1,
        items: ['first\ncontinued **bold**', 'second', 'third'],
      },
      { type: 'list', ordered: true, start: 3, items: ['alpha\ncontinued $x$', 'beta'] },
    ])
  })

  it('parses GFM tables with alignment and escaped pipes', () => {
    const src = [
      '| 語言 | 表達式 |',
      '| :--- | ---: |',
      '| **TS** | `a \\| b` |',
      '| C++ | $x^2$ |',
    ].join('\n')

    assert.deepStrictEqual(parseEditableBlocks(src), [
      {
        type: 'table',
        headers: ['語言', '表達式'],
        rows: [
          ['**TS**', '`a \\| b`'],
          ['C++', '$x^2$'],
        ],
      },
    ])
  })

  it('keeps a pipe table without a separator row as a paragraph', () => {
    assert.deepStrictEqual(parseEditableBlocks('| a | b |'), [
      { type: 'paragraph', text: '| a | b |' },
    ])
  })

  it('parses foldable callouts and plain blockquotes', () => {
    const src = [
      '> [!tip]+ 小提示',
      '> 第一行 **bold**',
      '>',
      '> 第三行 `code`',
      '',
      '> [!WARNING]- 注意',
      '> 內容',
      '',
      '> [!note] 一般',
      '> 內文',
    ].join('\n')

    assert.deepStrictEqual(parseEditableBlocks(src), [
      {
        type: 'callout',
        kind: 'tip',
        fold: 'open',
        title: '小提示',
        body: '第一行 **bold**\n\n第三行 `code`',
      },
      { type: 'callout', kind: 'WARNING', fold: 'closed', title: '注意', body: '內容' },
      { type: 'callout', kind: 'note', fold: null, title: '一般', body: '內文' },
    ])
  })

  it('preserves callout kind case and rejects a title without whitespace', () => {
    assert.deepStrictEqual(parseEditableBlocks('> [!Tip-X]+ Title\n> body'), [
      { type: 'callout', kind: 'Tip-X', fold: 'open', title: 'Title', body: 'body' },
    ])
    assert.deepStrictEqual(parseEditableBlocks('> [!tip]Title'), [
      { type: 'quote', text: '[!tip]Title' },
    ])
    assert.deepStrictEqual(parseEditableBlocks('> [!bad kind] Title'), [
      { type: 'quote', text: '[!bad kind] Title' },
    ])
  })

  it('keeps nested list lines inside the parent item with relative indentation', () => {
    assert.deepStrictEqual(
      parseEditableBlocks('- parent\n  - child\n    - grandchild\n- next'),
      [
        {
          type: 'list',
          ordered: false,
          start: 1,
          items: ['parent\n- child\n  - grandchild', 'next'],
        },
      ],
    )
    assert.deepStrictEqual(parseEditableBlocks('3. parent\n   - child'), [
      { type: 'list', ordered: true, start: 3, items: ['parent\n- child'] },
    ])
    assert.equal(
      serializeEditableBlocks(parseEditableBlocks('- parent\n  - child\n    - grandchild')),
      '- parent\n  - child\n    - grandchild\n',
    )
    assert.equal(
      serializeEditableBlocks(parseEditableBlocks('3. parent\n   - child')),
      '3. parent\n   - child\n',
    )
  })

  it('keeps soft line breaks inside a paragraph', () => {
    assert.deepStrictEqual(parseEditableBlocks('soft\nbreak'), [
      { type: 'paragraph', text: 'soft\nbreak' },
    ])
    assert.equal(serializeEditableBlocks(parseEditableBlocks('soft\nbreak')), 'soft\nbreak\n')
  })

  it('ignores blank lines and returns no blocks for empty input', () => {
    assert.deepStrictEqual(parseEditableBlocks(''), [])
    assert.deepStrictEqual(parseEditableBlocks('\n\n   \n'), [])
  })
})

describe('serializeEditableBlocks', () => {
  it('serializes each block into canonical Markdown', () => {
    const blocks: EditableMarkdownBlock[] = [
      { type: 'heading', level: 3, text: '**Bold** title' },
      { type: 'paragraph', text: 'A paragraph with $x^2$ and [link](url).' },
      { type: 'list', ordered: true, start: 2, items: ['one', 'two\ndetail'] },
      { type: 'list', ordered: false, start: 1, items: ['first', 'second'] },
      {
        type: 'table',
        headers: ['a', 'b'],
        rows: [['x \\| y', '**z**']],
      },
      { type: 'callout', kind: 'tip', fold: 'open', title: 'Hint', body: 'line one\n\nline two' },
      { type: 'code', language: 'ts', code: 'const x = 1' },
      { type: 'quote', text: 'quoted\n\nafter blank' },
      { type: 'rule' },
    ]

    assert.equal(
      serializeEditableBlocks(blocks),
      [
        '### **Bold** title',
        '',
        'A paragraph with $x^2$ and [link](url).',
        '',
        '2. one',
        '3. two',
        '   detail',
        '',
        '- first',
        '- second',
        '',
        '| a | b |',
        '| --- | --- |',
        '| x \\| y | **z** |',
        '',
        '> [!tip]+ Hint',
        '> line one',
        '>',
        '> line two',
        '',
        '```ts',
        'const x = 1',
        '```',
        '',
        '> quoted',
        '>',
        '> after blank',
        '',
        '---',
        '',
      ].join('\n'),
    )
  })

  it('ends a non-empty document with exactly one newline', () => {
    assert.equal(serializeEditableBlocks([]), '')
    assert.equal(serializeEditableBlocks([{ type: 'paragraph', text: 'x' }]), 'x\n')
    assert.equal(
      serializeEditableBlocks([
        { type: 'paragraph', text: 'x' },
        { type: 'paragraph', text: 'y' },
      ]),
      'x\n\ny\n',
    )
  })

  it('does not emit an extra quote line for an empty callout body', () => {
    const callout: EditableMarkdownBlock = {
      type: 'callout',
      kind: 'note',
      fold: null,
      title: '',
      body: '',
    }
    assert.equal(serializeEditableBlocks([callout]), '> [!note]\n')
    assert.deepStrictEqual(parseEditableBlocks('> [!note]\n'), [callout])
  })

  it('escapes unescaped table pipes but preserves existing escapes', () => {
    const src = '| a \\| b | c |\n| --- | --- |\n| raw | pipe |'
    const blocks = parseEditableBlocks(src)
    assert.equal(
      serializeEditableBlocks(blocks),
      '| a \\| b | c |\n| --- | --- |\n| raw | pipe |\n',
    )
  })

  it('does not lengthen already escaped table pipes', () => {
    const src = '| a \\| b |\n| --- |\n| c \\| d |\n'
    const serialized = serializeEditableBlocks(parseEditableBlocks(src))
    assert.equal(serialized, src)
    assert.equal(serialized.length, src.length)
  })

  it('widens the fence when code contains backticks', () => {
    const source: EditableMarkdownBlock[] = [
      { type: 'code', language: 'md', code: '```js\nconst x = 1\n```' },
    ]
    const serialized = serializeEditableBlocks(source)
    assert.equal(serialized, '~~~md\n```js\nconst x = 1\n```\n~~~\n')
    assert.deepStrictEqual(parseEditableBlocks(serialized), source)
  })
})

describe('parse -> serialize -> parse round trips', () => {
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

  for (const [index, source] of fixtures.entries()) {
    it(`keeps block structure stable for fixture ${index + 1}`, () => {
      const once = parseEditableBlocks(source)
      const serialized = serializeEditableBlocks(once)
      assert.deepStrictEqual(parseEditableBlocks(serialized), once)
    })
  }

  it('keeps a mixed document stable across two serializations', () => {
    const source = [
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

    const first = parseEditableBlocks(source)
    const once = serializeEditableBlocks(first)
    const twice = serializeEditableBlocks(parseEditableBlocks(once))
    assert.equal(twice, once)
    assert.deepStrictEqual(parseEditableBlocks(once), first)
  })
})
