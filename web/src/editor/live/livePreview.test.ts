import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import { JSDOM } from 'jsdom'

// CodeMirror's view module expects a DOM when it loads.
const dom = new JSDOM('<!doctype html><html><body></body></html>')
Object.assign(globalThis, {
  window: dom.window,
  document: dom.window.document,
  MutationObserver: dom.window.MutationObserver,
})

const { EditorState } = await import('@codemirror/state')
const { markdown, markdownLanguage } = await import('@codemirror/lang-markdown')
const { livePreviewDecorations, livePreviewField, livePreviewFocus, livePreviewHost } = await import('./livePreview.ts')
type Host = import('./livePreview.ts').LivePreviewHost

function decorationsOf(doc: string, kind: 'card' | 'note', cursor = doc.length, focused = true) {
  const host: Host = {
    kind,
    mountBlock: () => () => {},
    mountEmbed: () => () => {},
    editStructured: () => {},
    labels: { edit: 'Edit' },
  }
  const created = EditorState.create({
    doc,
    selection: { anchor: cursor },
    extensions: [markdown({ base: markdownLanguage }), livePreviewHost.of(host), livePreviewField],
  })
  const state = focused
    ? created.update({ effects: livePreviewFocus.of(true) }).state
    : created
  const found: Array<{ from: number; to: number; what: string }> = []
  state.field(livePreviewDecorations).decorations.between(0, doc.length, (from, to, value) => {
    const spec = value.spec as { class?: string; widget?: object }
    found.push({ from, to, what: spec.class ?? spec.widget?.constructor.name ?? 'hidden' })
  })
  return found
}

const NOTE = [
  '# Overview',
  'Runs in the **matrix**.',
  '',
  '- one',
  '- two',
  '',
  '| a | b |',
  '| --- | --- |',
  '| 1 | 2 |',
  '',
  '$$',
  'x^2',
  '$$',
  '',
  '![[Citrate]]',
  '',
  '## Next',
].join('\n')

describe('live preview decorations', () => {
  it('renders headings, emphasis, lists, tables, math and embeds away from the cursor', () => {
    const found = decorationsOf(NOTE, 'note')
    const kinds = found.map((item) => item.what)
    assert.ok(kinds.includes('cm-rf-heading cm-rf-h1'))
    assert.ok(kinds.includes('cm-rf-heading cm-rf-h2'))
    assert.equal(kinds.filter((what) => what === 'BulletWidget').length, 2)
    assert.ok(kinds.includes('HtmlBlockWidget'), 'table drawn as a widget')
    assert.ok(kinds.includes('ReactBlockWidget'), 'display math drawn as a block')
    assert.ok(kinds.includes('EmbedWidget'), 'card embed drawn as a widget')
    // `# ` and both `**` markers are hidden.
    assert.ok(found.some((item) => item.from === 0 && item.to === 2 && item.what === 'hidden'))
  })

  it('shows the Markdown source of the line the cursor is on', () => {
    const tableStart = NOTE.indexOf('| a |')
    const found = decorationsOf(NOTE, 'note', tableStart + 2)
    assert.ok(!found.some((item) => item.what === 'HtmlBlockWidget'))
    const headingFound = decorationsOf(NOTE, 'note', 3)
    assert.ok(!headingFound.some((item) => item.from === 0 && item.what === 'hidden'))
  })

  it('keeps the brackets of an embed the cursor is on', () => {
    const start = NOTE.indexOf('![[Citrate]]')
    const found = decorationsOf(NOTE, 'note', start + '![[Citrate]]'.length)
    assert.ok(!found.some((item) => item.from >= start && item.to <= start + 12))
  })

  it('renders the cursor line too while the editor is not focused', () => {
    const tableStart = NOTE.indexOf('| a |')
    const found = decorationsOf(NOTE, 'note', tableStart + 2, false)
    assert.ok(found.some((item) => item.what === 'HtmlBlockWidget'))
  })

  it('leaves embeds as text in knowledge cards', () => {
    const found = decorationsOf(NOTE, 'card', 0)
    assert.ok(!found.some((item) => item.what === 'EmbedWidget'))
  })
})
