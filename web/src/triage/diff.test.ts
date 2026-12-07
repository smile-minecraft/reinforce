import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import type { BatchOperation, KnowledgeCard } from '../api/types.ts'
import { diffOperation, diffStats, diffText, tokenize } from './diff.ts'

function card(fields: Partial<KnowledgeCard>): BatchOperation {
  return {
    op: 'knowledge_card',
    id: 'c1',
    data: {
      id: 'c1',
      subject: 'physics',
      topics: [],
      title: 'Triple point',
      blocks: [{ type: 'markdown', text: 'Solid, liquid and gas coexist.' }],
      anchor_ids: [],
      status: 'published',
      verification: 'unchecked',
      unsure_count: 0,
      metadata: {},
      created_at: '',
      updated_at: '',
      ...fields,
    },
  }
}

describe('diffText', () => {
  it('keeps identical text as one unchanged run', () => {
    assert.deepEqual(diffText('same words', 'same words'), [{ kind: 'same', text: 'same words' }])
  })

  it('marks a replaced word as removed then added', () => {
    assert.deepEqual(diffText('the red fox', 'the blue fox'), [
      { kind: 'same', text: 'the ' },
      { kind: 'del', text: 'red' },
      { kind: 'add', text: 'blue' },
      { kind: 'same', text: ' fox' },
    ])
  })

  it('compares CJK text character by character', () => {
    assert.deepEqual(tokenize('都需要吸收'), ['都', '需', '要', '吸', '收'])
    assert.deepEqual(diffText('都需要吸收潛熱', '都要吸收潛熱'), [
      { kind: 'same', text: '都' },
      { kind: 'del', text: '需' },
      { kind: 'same', text: '要吸收潛熱' },
    ])
  })

  it('reproduces both sides exactly', () => {
    const before = 'Line one\n\nLine two has words'
    const after = 'Line one\nLine 2 has more words\n'
    const segments = diffText(before, after)
    const old = segments.filter((s) => s.kind !== 'add').map((s) => s.text).join('')
    const next = segments.filter((s) => s.kind !== 'del').map((s) => s.text).join('')
    assert.equal(old, before)
    assert.equal(next, after)
  })
})

describe('diffOperation', () => {
  it('reports each field with its own status and hides nothing silently', () => {
    const fields = diffOperation(
      card({}),
      card({ title: 'Triple point of water', topics: ['phase'] }),
    )
    const byKey = Object.fromEntries(fields.map((field) => [field.key, field.status]))
    assert.equal(byKey.title, 'changed')
    assert.equal(byKey.topics, 'added')
    assert.equal(byKey.subject, 'same')
    assert.equal(byKey.content, 'same')
    assert.deepEqual(diffStats(fields), { added: 3, removed: 0 })
  })
})

describe('diffText line alignment', () => {
  it('shows an inserted table row as one added line', () => {
    const before = '| a | 1 |\n| c | 3 |\n'
    const after = '| a | 1 |\n| b | 2 |\n| c | 3 |\n'
    assert.deepEqual(diffText(before, after), [
      { kind: 'same', text: '| a | 1 |\n' },
      { kind: 'add', text: '| b | 2 |\n' },
      { kind: 'same', text: '| c | 3 |\n' },
    ])
  })

  it('keeps punctuation out of the changed word', () => {
    assert.deepEqual(diffText('phase changes', 'phase changes, freezing'), [
      { kind: 'same', text: 'phase changes' },
      { kind: 'add', text: ', freezing' },
    ])
  })
})
